//! Shared command, telemetry event, result, and vault diff contracts between
//! `pandora-core` (`engine`, `vault`, `report`) and `pandora-gui`.

use crate::{
    cal72_monitor::{Cal72MonitorConfig, Cal72Sample, Cal72SlotAnalysis},
    manual_specs::{
        AlignedVerifyPoint, CalInterval, Meter3458ARefTier, VerificationPointProfile, ACI_VERIFY,
        ACV_3_23, DCI_VERIFY, DCV_3_18, OHM_3_16,
    },
    CableHarnessMode, CalibrationPhase, CalibratorBackupManifest, OperationMode, SampleBurstStats,
    SpecGrade, UnitsBasis, WiringGroup,
};
use chrono::{DateTime, Utc};
pub use pandora_instruments::fluke5700::{
    append_cal_shifts_csv, append_calcheck_csv, build_calcheck_execution_from_text,
    load_calcheck_csv, parse_fluke_cal_report, save_cal_report_text, CalCheckExecution,
    CalCheckHistoryRow, CalCheckShiftEntry, CurrentPostSelection, FlukeCalInternalRef,
    FlukeCalReportKind, FlukeCalShiftRow, FlukeCalStandardUsed, ParsedFlukeCalReport,
};
use pandora_instruments::{
    hp3458a::Meter3458ABackup, CalFunction, CalibratorLiveState, CalibratorModel,
    Meter3458ALiveState, MeterOcompMode,
};
use pandora_transport::{BusEvent, EndpointConfig};
use serde::{Deserialize, Serialize};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

fn default_io_timeout_secs() -> u64 {
    15
}

fn default_cal_spec_interval() -> CalInterval {
    CalInterval::Days90
}

fn default_ocomp_delay_secs() -> f64 {
    0.2
}

fn default_true() -> bool {
    true
}

fn default_k2001_nplc() -> f64 {
    10.0
}

fn default_env_sensor_host() -> String {
    "127.0.0.1".to_string()
}

fn default_env_sensor_port() -> u16 {
    10001
}

pub const ADJUSTMENT_UNLOCK_PASSWORD: &str = "I_am_expert_PPM";

pub use pandora_cal_specs::{CalibrationValidationStatus, CalibratorFamily};

/// Operator selection for the calibrator current output terminal (`CUR_POST NORMAL | AUX | BOOST`)
/// or standalone external transconductance amplifier (`Datron 4600 Solo 1 A/V`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CurrentPostChoice {
    #[default]
    Aux,
    Normal,
    Boost5725A,
    /// Standalone Datron Model 4600 transconductance amplifier in Solo Mode (`1 A/V`,
    /// host drives `0..±11 V` DC or `0.9..11 V` RMS AC into 4600 HI/LO INPUT, hard clamped `<= 11.0 V`).
    Datron4600Solo,
}

impl CurrentPostChoice {
    pub const ALL: [Self; 4] = [
        Self::Aux,
        Self::Normal,
        Self::Boost5725A,
        Self::Datron4600Solo,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Aux => "AUX (Direct <= 2.2 A)",
            Self::Normal => "NORMAL (OUTPUT HI)",
            Self::Boost5725A => "IB5725 (5725A 11 A)",
            Self::Datron4600Solo => "Datron 4600 Solo (1 A/V, <= 11 A)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Aux => "AUX",
            Self::Normal => "NORMAL",
            Self::Boost5725A => "5725A",
            Self::Datron4600Solo => "4600-Solo",
        }
    }

    pub const fn is_datron_4600_solo(self) -> bool {
        matches!(self, Self::Datron4600Solo)
    }

    pub const fn to_fluke_selection(self) -> CurrentPostSelection {
        match self {
            Self::Aux => CurrentPostSelection::Aux,
            Self::Normal => CurrentPostSelection::Normal,
            Self::Boost5725A => CurrentPostSelection::Boost5725A,
            // In Solo mode the host calibrator drives voltage on OUTPUT HI/LO into the 4600 INPUT.
            Self::Datron4600Solo => CurrentPostSelection::Normal,
        }
    }
}

/// Primary reference DMM model configured on the calibration bench (`Pandora-57xx` / `Pandora-Datron`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PrimaryReferenceDmm {
    /// HP / Agilent / Keysight 3458A (default).
    #[default]
    Hp3458A,
    /// Datron / Wavetek 1271 8½-Digit Automated Systems DMM.
    Datron1271,
    /// Datron / Wavetek 1281 8½-Digit Standards Lab DMM.
    Datron1281,
    /// Datron / Wavetek 4950 Multifunction Transfer Standard.
    Datron4950,
    /// Fluke 8508A 8½-Digit Reference Multimeter.
    Fluke8508a,
    /// Keithley Model 2001 7½-Digit High Performance DMM (with B-firmware 1801 preamp support).
    Keithley2001,
    /// Keithley Model 2002 8½-Digit High Performance DMM.
    Keithley2002,
    /// HP / Agilent / Keysight 34420A 7½-Digit NanoVolt / Micro-Ohm Meter.
    Hp34420a,
    /// Keithley Model 182 / 182-M 6½-Digit Sensitive Digital Voltmeter (Nanovoltmeter).
    Keithley182,
    /// Keithley Model 2182 / 2182A 7½-Digit Dual-Channel Nanovoltmeter.
    Keithley2182,
    /// Siglent SDM3065X / SDM3065X-SC 6½-Digit Digital Multimeter.
    SiglentSdm3065x,
}

impl PrimaryReferenceDmm {
    pub const ALL: [Self; 11] = [
        Self::Hp3458A,
        Self::Datron1271,
        Self::Datron1281,
        Self::Datron4950,
        Self::Fluke8508a,
        Self::Keithley2001,
        Self::Keithley2002,
        Self::Hp34420a,
        Self::Keithley182,
        Self::Keithley2182,
        Self::SiglentSdm3065x,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hp3458A => "HP 3458A",
            Self::Datron1271 => "Datron 1271",
            Self::Datron1281 => "Datron 1281",
            Self::Datron4950 => "Datron 4950",
            Self::Fluke8508a => "Fluke 8508A",
            Self::Keithley2001 => "Keithley 2001",
            Self::Keithley2002 => "Keithley 2002",
            Self::Hp34420a => "HP 34420A",
            Self::Keithley182 => "Keithley 182",
            Self::Keithley2182 => "Keithley 2182 / 2182A",
            Self::SiglentSdm3065x => "Siglent SDM3065X",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Hp3458A => "3458A",
            Self::Datron1271 => "1271",
            Self::Datron1281 => "1281",
            Self::Datron4950 => "4950",
            Self::Fluke8508a => "8508A",
            Self::Keithley2001 => "2001",
            Self::Keithley2002 => "2002",
            Self::Hp34420a => "34420A",
            Self::Keithley182 => "K182",
            Self::Keithley2182 => "2182/A",
            Self::SiglentSdm3065x => "SDM3065X",
        }
    }

    pub const fn default_sim_profile(self) -> &'static str {
        match self {
            Self::Hp3458A => "hp3458a",
            Self::Datron1271 => "datron1271",
            Self::Datron1281 => "datron1281",
            Self::Datron4950 => "datron4950",
            Self::Fluke8508a => "fluke8508a",
            Self::Keithley2001 => "keithley2001",
            Self::Keithley2002 => "keithley2002",
            Self::Hp34420a => "hp34420a",
            Self::Keithley182 => "keithley182",
            Self::Keithley2182 => "keithley2182",
            Self::SiglentSdm3065x => "siglent_sdm3065x",
        }
    }

    /// Maximum direct AC voltage input (V RMS) supported without an external AC transfer standard.
    pub const fn max_direct_acv_rms(self) -> f64 {
        match self {
            Self::Datron1281 | Self::Datron1271 | Self::Datron4950 | Self::Fluke8508a => 1000.0,
            Self::Keithley2002 | Self::Keithley2001 => 750.0,
            Self::Hp3458A | Self::SiglentSdm3065x => 700.0,
            Self::Hp34420a | Self::Keithley182 | Self::Keithley2182 => 0.0,
        }
    }

    /// Maximum direct AC voltage-frequency product (V·Hz) supported by this Reference DMM.
    pub const fn max_direct_acv_volt_hz(self) -> f64 {
        match self {
            Self::Datron1281 | Self::Datron1271 | Self::Datron4950 | Self::Fluke8508a => 2.0e7,
            Self::Keithley2002 | Self::Keithley2001 => 2.0e7,
            Self::Hp3458A | Self::SiglentSdm3065x => 1.0e7,
            Self::Hp34420a | Self::Keithley182 | Self::Keithley2182 => 0.0,
        }
    }

    /// Maximum direct DC/AC current input (A) supported without an external current shunt.
    ///
    /// Note: Datron 1281 rear-panel current fuse F2 is rated `F1.6A H` (1.6 A fast-acting IEC /
    /// 2 A UL/CSA) with nominal full range `1.000 000 A` (User's Handbook p. vi, 1-5, 6-5).
    /// Direct current is therefore capped at `1.05 A` so 1.9 A DC / 1.9 A RMS AC (2.69 A peak)
    /// requires an external current shunt and cannot blow F2.
    pub const fn max_direct_current_amps(self) -> f64 {
        match self {
            Self::Fluke8508a => 20.0,
            Self::SiglentSdm3065x => 10.0,
            Self::Keithley2002 | Self::Keithley2001 => 2.1,
            Self::Hp3458A | Self::Datron1281 | Self::Datron1271 | Self::Datron4950 => 1.05,
            Self::Hp34420a | Self::Keithley182 | Self::Keithley2182 => 0.0,
        }
    }

    /// OEM manual validation status for live hardware DMM calibration/adjustment workflows.
    ///
    /// Only HP 3458A external artifact adjustment is currently OEM-validated for live hardware;
    /// all other DMM adjustment workflows are restricted to Dry-Run Preview / Simulator Only.
    pub const fn calibration_validation_status(self) -> CalibrationValidationStatus {
        match self {
            Self::Hp3458A => CalibrationValidationStatus::OemValidated,
            Self::Datron1271
            | Self::Datron1281
            | Self::Datron4950
            | Self::Fluke8508a
            | Self::Keithley2001
            | Self::Keithley2002
            | Self::Hp34420a
            | Self::Keithley182
            | Self::Keithley2182
            | Self::SiglentSdm3065x => CalibrationValidationStatus::DryRunOnly,
        }
    }

    /// Returns `true` when this DMM's calibration/adjustment procedure is OEM-validated for live hardware.
    pub const fn oem_calibration_validated(self) -> bool {
        self.calibration_validation_status().is_live_allowed()
    }

    /// Returns `true` when the active Reference DMM can measure `(func, nominal_abs, freq_hz)`
    /// directly on its own input terminals without an external AC transfer standard or shunt.
    pub fn supports_direct_point(
        self,
        func: pandora_instruments::CalFunction,
        nominal_abs: f64,
        freq_hz: Option<f64>,
    ) -> bool {
        match func {
            pandora_instruments::CalFunction::DcVolts => nominal_abs <= 1005.0,
            pandora_instruments::CalFunction::AcVolts
            | pandora_instruments::CalFunction::WidebandAc => {
                let max_v = self.max_direct_acv_rms();
                if max_v <= 0.0 || nominal_abs < 5.0e-3 || nominal_abs > max_v * 1.005 {
                    return false;
                }
                if let Some(f) = freq_hz {
                    if nominal_abs * f > self.max_direct_acv_volt_hz() * 1.005 {
                        return false;
                    }
                }
                true
            }
            pandora_instruments::CalFunction::DcCurrent
            | pandora_instruments::CalFunction::AcCurrent => {
                let max_i = self.max_direct_current_amps();
                max_i > 0.0 && nominal_abs <= max_i
            }
            pandora_instruments::CalFunction::Resistance2W
            | pandora_instruments::CalFunction::Resistance4W => true,
        }
    }
}

/// Operator selection for the Fluke 5790A AC Measurement Standard input terminal (`INPUT 1` vs `INPUT 2`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Meter5790AInputChoice {
    #[default]
    Input1,
    Input2,
    Wbnd,
}

impl Meter5790AInputChoice {
    pub const fn to_driver_input(self) -> pandora_instruments::Fluke5790AInput {
        match self {
            Self::Input1 => pandora_instruments::Fluke5790AInput::Input1,
            Self::Input2 => pandora_instruments::Fluke5790AInput::Input2,
            Self::Wbnd => pandora_instruments::Fluke5790AInput::Wbnd,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Input1 => "INPUT 1",
            Self::Input2 => "INPUT 2",
            Self::Wbnd => "WBND (Opt 03)",
        }
    }
}

/// Fluke 5790A digital filter response selection (`DFILT <OFF|FAST|MEDIUM|SLOW>`, or `Auto` frequency-adaptive).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Meter5790ADfiltMode {
    #[default]
    Auto,
    Off,
    Fast,
    Medium,
    Slow,
}

impl Meter5790ADfiltMode {
    pub const ALL: [Self; 5] = [Self::Auto, Self::Off, Self::Fast, Self::Medium, Self::Slow];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (By Freq)",
            Self::Off => "OFF",
            Self::Fast => "FAST",
            Self::Medium => "MEDIUM",
            Self::Slow => "SLOW",
        }
    }

    pub const fn scpi_token(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Off => Some("OFF"),
            Self::Fast => Some("FAST"),
            Self::Medium => Some("MEDIUM"),
            Self::Slow => Some("SLOW"),
        }
    }

    pub const fn as_option_str(self) -> &'static str {
        match self.scpi_token() {
            Some(tok) => tok,
            None => "AUTO",
        }
    }
}

/// Fluke 5790A digital filter restart threshold (`DFILT <mode>,<FINE|MEDIUM|COARSE>`, or `Auto` -> `MEDIUM`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Meter5790ADfiltRestart {
    #[default]
    Auto,
    Fine,
    Medium,
    Coarse,
}

impl Meter5790ADfiltRestart {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Fine, Self::Medium, Self::Coarse];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (MEDIUM)",
            Self::Fine => "FINE",
            Self::Medium => "MEDIUM",
            Self::Coarse => "COARSE",
        }
    }

    pub const fn scpi_token(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Fine => Some("FINE"),
            Self::Medium => Some("MEDIUM"),
            Self::Coarse => Some("COARSE"),
        }
    }

    pub const fn as_option_str(self) -> &'static str {
        match self.scpi_token() {
            Some(tok) => tok,
            None => "MEDIUM",
        }
    }
}

/// Persistent operator-entered instrument nicknames ("User tag") documented in UI headers, logs, CSV/JSON, and PDF reports.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstrumentUserTags {
    #[serde(default)]
    pub calibrator: String,
    #[serde(default)]
    pub meter_3458a: String,
    #[serde(default)]
    pub meter_5790a: String,
    #[serde(default)]
    pub thp_sensor: String,
    #[serde(default)]
    pub disciplined_dut_dmm: String,
}

impl InstrumentUserTags {
    pub fn is_empty(&self) -> bool {
        self.calibrator.trim().is_empty()
            && self.meter_3458a.trim().is_empty()
            && self.meter_5790a.trim().is_empty()
            && self.thp_sensor.trim().is_empty()
            && self.disciplined_dut_dmm.trim().is_empty()
    }
}

/// Persistent per-instrument option to keep the configured user tag / display name shown on
/// the instrument's front-panel display while active (where supported by the driver).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstrumentKeepDisplayFlags {
    #[serde(default)]
    pub calibrator: bool,
    #[serde(default)]
    pub meter_3458a: bool,
    #[serde(default)]
    pub meter_5790a: bool,
    #[serde(default)]
    pub disciplined_dut_dmm: bool,
}

/// Optional LAN Temperature / Humidity / Barometric Pressure (THP) sensor configuration (`host:port`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvSensorConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_env_sensor_host")]
    pub host: String,
    #[serde(default = "default_env_sensor_port")]
    pub port: u16,
}

impl Default for EnvSensorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: default_env_sensor_host(),
            port: default_env_sensor_port(),
        }
    }
}

/// Calibration campaign data-capture stage (`As-Found` pre-adjustment vs `As-Returned` post-adjustment).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptureStageMode {
    #[default]
    AsFound,
    AsReturned,
}

impl CaptureStageMode {
    pub const ALL: [Self; 2] = [Self::AsFound, Self::AsReturned];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AsFound => "As-Found",
            Self::AsReturned => "As-Returned",
        }
    }
}

/// Explicit per-point reference detector routing override in `3. Test Point Protocol`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PointDetectorChoice {
    #[default]
    Auto,
    Hp3458ADcv,
    Hp3458AAcv,
    Hp3458AOhmf4W,
    Hp3458AOhm2W,
    Hp3458ADci,
    Hp3458AAci,
    Fluke5790A,
    Mil6010bDcc,
}

impl PointDetectorChoice {
    pub const ALL: [Self; 9] = [
        Self::Auto,
        Self::Hp3458ADcv,
        Self::Hp3458AAcv,
        Self::Hp3458AOhmf4W,
        Self::Hp3458AOhm2W,
        Self::Hp3458ADci,
        Self::Hp3458AAci,
        Self::Fluke5790A,
        Self::Mil6010bDcc,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Bench Config)",
            Self::Hp3458ADcv => "3458A DCV",
            Self::Hp3458AAcv => "3458A ACV (SYNC)",
            Self::Hp3458AOhmf4W => "3458A OHMF (4W)",
            Self::Hp3458AOhm2W => "3458A OHM (2W)",
            Self::Hp3458ADci => "3458A DCI",
            Self::Hp3458AAci => "3458A ACI",
            Self::Fluke5790A => "Fluke 5790A AC",
            Self::Mil6010bDcc => "MIL 6010B DCC",
        }
    }

    pub const fn short_code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Hp3458ADcv => "3458a_dcv",
            Self::Hp3458AAcv => "3458a_acv",
            Self::Hp3458AOhmf4W => "3458a_ohmf",
            Self::Hp3458AOhm2W => "3458a_ohm2w",
            Self::Hp3458ADci => "3458a_dci",
            Self::Hp3458AAci => "3458a_aci",
            Self::Fluke5790A => "5790a",
            Self::Mil6010bDcc => "mil6010b",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "3458a_dcv" | "hp3458a_dcv" | "dcv" => Self::Hp3458ADcv,
            "3458a_acv" | "hp3458a_acv" | "acv" => Self::Hp3458AAcv,
            "3458a_ohmf" | "hp3458a_ohmf_4w" | "ohmf" | "4w" => Self::Hp3458AOhmf4W,
            "3458a_ohm2w" | "hp3458a_ohm_2w" | "ohm2w" | "2w" => Self::Hp3458AOhm2W,
            "3458a_dci" | "hp3458a_dci" | "dci" => Self::Hp3458ADci,
            "3458a_aci" | "hp3458a_aci" | "aci" => Self::Hp3458AAci,
            "5790a" | "fluke5790a" | "fluke_5790a" => Self::Fluke5790A,
            "mil6010b" | "6010b" | "dcc" | "mil_6010b" | "mil6010b_dcc" => Self::Mil6010bDcc,
            _ => Self::Auto,
        }
    }
}

/// Per-point 2-wire / 4-wire remote sense selection for `Test Points Editor`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum SenseModeChoice {
    /// Automatic default for function & range (2W for ACV/DCI/ACI/HV/high-OHM; 4W for low-OHM and Datron mid-range DCV).
    #[default]
    Auto,
    /// Force 2-wire local sense (`S0=` on Datron / `EXTSENSE OFF` on Fluke 57xx).
    TwoWire,
    /// Force 4-wire remote sense (`S1=` on Datron / `EXTSENSE ON` on Fluke 57xx), subject to hardware safety/range interlocks.
    FourWire,
}

impl SenseModeChoice {
    pub const ALL: [Self; 3] = [Self::Auto, Self::TwoWire, Self::FourWire];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::TwoWire => "2W",
            Self::FourWire => "4W",
        }
    }

    pub const fn short_code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::TwoWire => "2w",
            Self::FourWire => "4w",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "2w" | "2-wire" | "2wire" | "local" | "off" | "s0" => Self::TwoWire,
            "4w" | "4-wire" | "4wire" | "remote" | "extsense" | "on" | "s1" => Self::FourWire,
            _ => Self::Auto,
        }
    }
}

pub fn default_point_retries() -> usize {
    2
}

/// Largest per-point retry count. The sequencer's retry control and the JSON loader both use it.
pub const MAX_POINT_RETRIES: usize = 10;

/// Loads `max_retries` from a file, holding it to [`MAX_POINT_RETRIES`] like the sequencer control.
fn deserialize_point_retries<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(usize::deserialize(deserializer)?.min(MAX_POINT_RETRIES))
}

/// User-editable test point row for [`VerificationPointProfile::CustomTable`] and UI protocol previews.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditableTestPoint {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub function: String,
    pub range_token: String,
    pub value: f64,
    pub unit: String,
    #[serde(default)]
    pub freq_hz: f64,
    #[serde(default)]
    pub range_lock_from: Option<f64>,
    #[serde(default)]
    pub custom_ref_uncert_ppm: Option<f64>,
    #[serde(default)]
    pub dmm_range_override: Option<f64>,
    #[serde(default)]
    pub samples_override: Option<usize>,
    #[serde(default)]
    pub reject_override: Option<usize>,
    #[serde(default)]
    pub nplc_override: Option<f64>,
    /// HP 3458A ACV/ACI aperture integration time override in seconds (`5e-7 ..= 1.0` s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aper_override: Option<f64>,
    #[serde(default)]
    pub soak_delay_secs: Option<f64>,
    #[serde(default)]
    pub detector_override: PointDetectorChoice,
    /// Per-point retry count before aborting or recording a fault (default `2`).
    #[serde(
        default = "default_point_retries",
        deserialize_with = "deserialize_point_retries"
    )]
    pub max_retries: usize,
    /// Optional explicit operator confirmation gate message shown in STBY before this test point executes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_before: Option<String>,
    /// Optional wiring diagram to display inside the unified operator gate modal for this `GATE` row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiring_group: Option<WiringGroup>,
    /// Optional list of device identifiers to trigger in parallel during this step (e.g. `["3458A", "5790A"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parallel_triggers: Vec<String>,
    /// Optional per-point 2W/4W remote sense override (`Auto` defaults ACV to 2W local sense).
    #[serde(default)]
    pub sense_mode: SenseModeChoice,
    /// Optional per-point MIL 6010B DCC bridge settings override when `detector_override == Mil6010bDcc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mil6010b_override: Option<pandora_instruments::Mil6010bConfig>,
    /// Optional fixed-point standard footprint ID (e.g. `"FP_STD_742A_10K"`) used as the
    /// reference source for this point instead of the active multifunction calibrator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_footprint_id: Option<String>,
    /// Optional per-point hardware Zero NULL (`MATH NULL` / `REL` / `SUB_C`) action.
    #[serde(default)]
    pub zero_null_action: crate::ZeroNullAction,
}

impl EditableTestPoint {
    /// Returns `true` when this protocol row is an explicit standalone operator `GATE` row.
    pub fn is_gate_row(&self) -> bool {
        self.function.trim().eq_ignore_ascii_case("GATE")
    }

    /// Returns `true` when this protocol row is an explicit mid-sequence `ACAL` gate row.
    pub fn is_acal_gate_row(&self) -> bool {
        self.function.trim().eq_ignore_ascii_case("ACAL")
    }

    /// Constructs a mid-sequence `ACAL` gate row for the Test Points Editor.
    pub fn acal_gate_row(mode: &str, group_tag: &str) -> Self {
        let mode_up = mode.trim().to_ascii_uppercase();
        let norm_mode = match mode_up.as_str() {
            "DCV" | "AC" | "ALL" | "OHMS" => mode_up,
            _ => "DCV".to_string(),
        };
        let range_token = if group_tag.trim().is_empty() {
            format!("ACAL:{norm_mode}")
        } else {
            format!("ACAL:{norm_mode}:{}", group_tag.trim().to_ascii_uppercase())
        };
        Self {
            enabled: true,
            function: "ACAL".to_string(),
            range_token,
            value: 0.0,
            unit: String::new(),
            freq_hz: 0.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: None,
            samples_override: None,
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: None,
            detector_override: PointDetectorChoice::Auto,
            max_retries: default_point_retries(),
            gate_before: Some(format!("ACAL {norm_mode}")),
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: SenseModeChoice::Auto,
            mil6010b_override: None,
            source_footprint_id: None,
            zero_null_action: Default::default(),
        }
    }

    /// Parses the requested HP 3458A `AcalKind` from an `ACAL` gate row's `range_token` or `gate_before`.
    pub fn parse_acal_kind(&self) -> pandora_instruments::hp3458a::AcalKind {
        let src = format!(
            "{} {}",
            self.range_token.to_ascii_uppercase(),
            self.gate_before
                .as_deref()
                .unwrap_or("")
                .to_ascii_uppercase()
        );
        if src.contains("ALL") {
            pandora_instruments::hp3458a::AcalKind::All
        } else if src.contains("OHM") {
            pandora_instruments::hp3458a::AcalKind::Ohms
        } else if src.contains("ACV") || src.contains(":AC") || src.ends_with(" AC") {
            pandora_instruments::hp3458a::AcalKind::Ac
        } else {
            pandora_instruments::hp3458a::AcalKind::DcVolts
        }
    }

    /// Returns `true` when this protocol row is an AC function (`ACV`, `ACI`, or `WBV`)
    /// where the HP 3458A uses `APER` (seconds) rather than `NPLC`.
    pub fn is_ac_function(&self) -> bool {
        matches!(
            self.function.trim().to_ascii_uppercase().as_str(),
            "ACV" | "ACI" | "WBV" | "WB" | "WIDEBAND"
        )
    }

    /// Creates a standalone explicit operator `GATE` row for `Test Points Editor`.
    pub fn new_gate(prompt: impl Into<String>) -> Self {
        Self::new_gate_with_wiring(prompt, None)
    }

    /// Creates a standalone explicit operator `GATE` row with an optional wiring diagram.
    pub fn new_gate_with_wiring(
        prompt: impl Into<String>,
        wiring_group: Option<WiringGroup>,
    ) -> Self {
        Self {
            enabled: true,
            function: "GATE".to_string(),
            range_token: "GATE".to_string(),
            value: 0.0,
            unit: String::new(),
            freq_hz: 0.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: None,
            samples_override: None,
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: None,
            detector_override: PointDetectorChoice::Auto,
            max_retries: 0,
            gate_before: Some(prompt.into()),
            wiring_group,
            parallel_triggers: Vec::new(),
            sense_mode: SenseModeChoice::Auto,
            mil6010b_override: None,
            source_footprint_id: None,
            zero_null_action: Default::default(),
        }
    }
}

/// Default thermal/relay/dielectric soak time (seconds) for a test point before sampling begins.
pub fn default_soak_delay_secs_for_point(
    family: CalibratorFamily,
    function: &str,
    range_token: &str,
    value: f64,
    freq_hz: f64,
) -> f64 {
    let fn_up = function.trim().to_ascii_uppercase();
    if family.is_fluke() {
        if let Some(adj) = crate::manual_specs::lookup_range_adjust_point(range_token) {
            if fn_up.starts_with("OHM") || value.abs() > 100.0 {
                return adj.settle_secs;
            }
        }
    }
    match fn_up.as_str() {
        "OHM" | "OHMF" | "OHM2W" | "RES4W" | "RES2W" => {
            let ohms = value.abs();
            if ohms >= 50.0e6 {
                20.0
            } else if ohms >= 5.0e6 {
                12.0
            } else if ohms >= 500.0e3 {
                8.0
            } else {
                5.0
            }
        }
        "ACV" | "WB" => {
            if value.abs() > 100.0 || range_token.eq_ignore_ascii_case("R8") {
                20.0
            } else if freq_hz > 0.0 && freq_hz < 40.0 {
                12.0
            } else if (freq_hz > 0.0 && freq_hz < 100.0) || value.abs() < 0.025 {
                8.0
            } else {
                5.0
            }
        }
        "DCI" | "ACI" => {
            if value.abs() >= 1.5 {
                15.0
            } else if value.abs() >= 0.5
                || (value.abs() > 0.0 && value.abs() <= 250.0e-6)
                || (freq_hz > 0.0 && freq_hz < 45.0)
            {
                12.0
            } else {
                6.0
            }
        }
        _ => {
            if value.abs() >= 500.0 || range_token.eq_ignore_ascii_case("R8") {
                20.0
            } else if value.abs() > 100.0 {
                15.0
            } else if value.abs() < 0.25 {
                6.0
            } else {
                5.0
            }
        }
    }
}

/// Safety threshold (in volts) above which a High-Voltage operator interlock gate is triggered.
pub const HV_GATE_THRESHOLD_V: f64 = 42.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProtocolWiringStage {
    Voltage2WLow,
    Voltage2WHv,
    Acv5790Low,
    Acv5790Hv,
    Ohm4W,
    Ohm2W,
    CurrentDirect,
    CurrentShunt3458,
    CurrentShunt5790,
}

impl ProtocolWiringStage {
    fn for_point(pt: &EditableTestPoint) -> Option<Self> {
        if pt.is_gate_row() {
            return None;
        }
        let fc = pt.function.trim().to_ascii_uppercase();
        let mag = pt
            .value
            .abs()
            .max(pt.range_lock_from.map(f64::abs).unwrap_or(0.0));
        let is_5790 = pt.detector_override == PointDetectorChoice::Fluke5790A;
        let is_locked_hv_range = pt.range_token.trim().eq_ignore_ascii_case("R8");
        match fc.as_str() {
            "DCV" => Some(if mag > HV_GATE_THRESHOLD_V || is_locked_hv_range {
                Self::Voltage2WHv
            } else {
                Self::Voltage2WLow
            }),
            "ACV" | "WB" => {
                if is_5790 {
                    Some(if mag > HV_GATE_THRESHOLD_V || is_locked_hv_range {
                        Self::Acv5790Hv
                    } else {
                        Self::Acv5790Low
                    })
                } else {
                    Some(if mag > HV_GATE_THRESHOLD_V || is_locked_hv_range {
                        Self::Voltage2WHv
                    } else {
                        Self::Voltage2WLow
                    })
                }
            }
            "OHM2W" | "RES2W" => Some(Self::Ohm2W),
            "OHM" | "OHMF" | "RES4W" => Some(if mag >= 10.0e6 {
                Self::Ohm2W
            } else {
                Self::Ohm4W
            }),
            "DCI" => Some(if mag > 1.05 {
                Self::CurrentShunt3458
            } else {
                Self::CurrentDirect
            }),
            "ACI" => {
                if is_5790 {
                    Some(Self::CurrentShunt5790)
                } else if mag > 1.05 {
                    Some(Self::CurrentShunt3458)
                } else {
                    Some(Self::CurrentDirect)
                }
            }
            _ => None,
        }
    }

    fn gate_prompt(self) -> &'static str {
        match self {
            Self::Voltage2WLow => {
                "Connect 2-Wire Voltage leads (Calibrator OUTPUT HI/LO -> Reference DMM INPUT HI/LO; <= 42 V)."
            }
            Self::Voltage2WHv => {
                "HIGH VOLTAGE (>42 V): Disconnect 4W SENSE HI/LO leads (2-Wire HI/LO only to Reference DMM) and verify HV-rated leads & safety clearance."
            }
            Self::Acv5790Low => {
                "Connect AC Voltage leads (Calibrator OUTPUT HI/LO -> Fluke 5790A INPUT 1/2; <= 42 V)."
            }
            Self::Acv5790Hv => {
                "HIGH VOLTAGE (>42 V AC): Verify HV-rated leads to Fluke 5790A INPUT 1/2 and safety clearance."
            }
            Self::Ohm4W => {
                "Connect 4-Wire Kelvin Resistance leads (Calibrator OUTPUT & SENSE HI/LO -> Reference DMM INPUT & OHMS SENSE HI/LO)."
            }
            Self::Ohm2W => {
                "Connect 2-Wire High-Resistance leads (Calibrator OUTPUT HI/LO -> Reference DMM INPUT HI/LO; disconnect SENSE leads)."
            }
            Self::CurrentDirect => {
                "Move HI lead to Reference DMM Current terminal (I / LO) for direct current (<= 1.05 A)."
            }
            Self::CurrentShunt3458 => {
                "HIGH CURRENT (>1.05 A): Insert external precision current shunt across Reference DMM Voltage HI/LO."
            }
            Self::CurrentShunt5790 => {
                "Connect Fluke A40B precision current shunt to Fluke 5790A SHUNT / INPUT 2 LO terminals."
            }
        }
    }

    fn wiring_group(self) -> WiringGroup {
        match self {
            Self::Voltage2WLow => WiringGroup::DmmVoltageLeads,
            Self::Voltage2WHv => WiringGroup::DmmHighVoltage2WireLeads,
            Self::Acv5790Low => WiringGroup::Extended5790AAcv {
                high_voltage_input: false,
            },
            Self::Acv5790Hv => WiringGroup::Extended5790AAcv {
                high_voltage_input: true,
            },
            Self::Ohm4W => WiringGroup::DmmResistance4WLeads,
            Self::Ohm2W => WiringGroup::DmmHighResistance2WGuarded,
            Self::CurrentDirect => WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            },
            Self::CurrentShunt3458 => WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: Some(1.0),
            },
            Self::CurrentShunt5790 => WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: Some(0.1),
            },
        }
    }
}

/// Inserts explicit, editable operator `GATE` rows before each required wiring or HV/high-current
/// transition so every physical lead change and safety boundary is visible in `3. Test Point Protocol`.
pub fn insert_required_protocol_gates(points: Vec<EditableTestPoint>) -> Vec<EditableTestPoint> {
    let mut out = Vec::with_capacity(points.len() + 10);
    let mut active_stage: Option<ProtocolWiringStage> = None;
    for pt in points {
        if let Some(stage) = ProtocolWiringStage::for_point(&pt) {
            if active_stage != Some(stage) {
                if !out.last().is_some_and(EditableTestPoint::is_gate_row) {
                    out.push(EditableTestPoint::new_gate_with_wiring(
                        stage.gate_prompt(),
                        Some(stage.wiring_group()),
                    ));
                }
                active_stage = Some(stage);
            }
        }
        out.push(pt);
    }
    out
}

/// Builds a full default list of [`EditableTestPoint`] rows from either the Fluke Service Manual
/// verification tables or the `10% / 50% / 100% / 110%` 3458A-aligned tables, including
/// same-range grouped `RANGELCK` Zero test points, 2-Wire Resistance (`OHM2W`), `1 kV` rows,
/// and explicit pre-populated operator `GATE` rows at every required wiring/safety transition.
/// Returns `true` if the given Fluke 5700A / 5720A / 5730A test point exceeds standalone mainframe
/// limits and therefore requires an attached active Fluke 5725A booster amplifier:
/// - `ACV` above `220 V`: standalone mainframe covers `220..250 V` at `15 Hz..1 kHz` and
///   `250..1100 V` at `50 Hz..1 kHz`; frequencies below `50 Hz` (above `250 V`), below `15 Hz`,
///   or above `1 kHz` require the 5725A amplifier.
/// - `DCI` / `ACI` above `2.2 A`: standalone mainframe ceiling is `2.2 A` (`2.2..11 A` requires 5725A).
pub fn fluke_point_requires_5725a(function: &str, value: f64, freq_hz: f64) -> bool {
    let v = value.abs();
    match function.trim().to_ascii_uppercase().as_str() {
        "ACV" => {
            if v <= 220.0 {
                false
            } else if v <= 250.0 {
                !(15.0..=1_000.0).contains(&freq_hz)
            } else {
                !(50.0..=1_000.0).contains(&freq_hz)
            }
        }
        "DCI" | "ACI" => v > 2.2,
        _ => false,
    }
}

/// Like [`default_editable_points_for_profile`], but when `has_5725a` is `false`, omits Fluke
/// test points that require an attached 5725A booster amplifier (e.g. `AC1100V` at `40 Hz` or
/// `> 1 kHz`, and current `> 2.2 A`).
pub fn default_editable_points_for_profile_with_5725a(
    profile: VerificationPointProfile,
    has_5725a: bool,
) -> Vec<EditableTestPoint> {
    let pts = default_editable_points_for_profile(profile);
    if has_5725a {
        return pts;
    }
    let filtered: Vec<EditableTestPoint> = pts
        .into_iter()
        .filter(|p| p.is_gate_row() || !fluke_point_requires_5725a(&p.function, p.value, p.freq_hz))
        .collect();
    insert_required_protocol_gates(filtered.into_iter().filter(|p| !p.is_gate_row()).collect())
}

pub fn default_editable_points_for_profile(
    profile: VerificationPointProfile,
) -> Vec<EditableTestPoint> {
    let map_aligned = |p: AlignedVerifyPoint| EditableTestPoint {
        enabled: true,
        function: p.function.to_string(),
        range_token: p.range_token.to_string(),
        value: p.nominal,
        unit: p.unit.to_string(),
        freq_hz: p.freq_hz,
        range_lock_from: p.range_lock_from,
        custom_ref_uncert_ppm: None,
        dmm_range_override: p.meter_fixed_range,
        samples_override: None,
        reject_override: None,
        nplc_override: None,
        aper_override: None,
        soak_delay_secs: None,
        detector_override: PointDetectorChoice::Auto,
        max_retries: default_point_retries(),
        gate_before: None,
        wiring_group: None,
        parallel_triggers: Vec::new(),
        sense_mode: SenseModeChoice::Auto,
        mil6010b_override: None,
        source_footprint_id: None,
        zero_null_action: Default::default(),
    };
    match profile {
        VerificationPointProfile::Fluke5790AAcv => {
            let mut out =
                fluke_5790a_alternate_acv_points(CalibratorFamily::Fluke5720A, false, true);
            out.extend(fluke_5790a_granular_aci_points(false));
            insert_required_protocol_gates(out)
        }
        VerificationPointProfile::Dmm3458AAligned | VerificationPointProfile::CustomTable => {
            let mut out = Vec::new();
            for fn_code in ["DCV", "OHM", "OHM2W", "ACV", "DCI", "ACI"] {
                out.extend(
                    crate::manual_specs::dmm_3458a_aligned_verify_points_for_function(fn_code)
                        .into_iter()
                        .map(map_aligned),
                );
            }
            insert_required_protocol_gates(out)
        }
        VerificationPointProfile::ServiceManual => {
            let mut out = Vec::new();
            let dcv_zeroes = crate::manual_specs::zero_verify_points_for_function("DCV");
            let mut emitted_dcv_zero_ranges: Vec<&str> = Vec::new();
            for r in DCV_3_18 {
                if !emitted_dcv_zero_ranges.contains(&r.range_token) {
                    emitted_dcv_zero_ranges.push(r.range_token);
                    if let Some(zp) = dcv_zeroes.iter().find(|z| z.range_token == r.range_token) {
                        out.push(map_aligned(*zp));
                    }
                }
                out.push(EditableTestPoint {
                    enabled: true,
                    function: "DCV".to_string(),
                    range_token: r.range_token.to_string(),
                    value: r.nominal,
                    unit: "V".to_string(),
                    freq_hz: 0.0,
                    range_lock_from: r.range_lock_from,
                    custom_ref_uncert_ppm: None,
                    dmm_range_override: None,
                    samples_override: None,
                    reject_override: None,
                    nplc_override: None,
                    aper_override: None,
                    soak_delay_secs: None,
                    detector_override: PointDetectorChoice::Auto,
                    max_retries: default_point_retries(),
                    gate_before: None,
                    wiring_group: None,
                    parallel_triggers: Vec::new(),
                    sense_mode: SenseModeChoice::Auto,
                    mil6010b_override: None,
                    source_footprint_id: None,
                    zero_null_action: Default::default(),
                });
            }
            out.extend(
                crate::manual_specs::zero_verify_points_for_function("OHM")
                    .into_iter()
                    .map(map_aligned),
            );
            for r in OHM_3_16 {
                out.push(EditableTestPoint {
                    enabled: true,
                    function: "OHM".to_string(),
                    range_token: r.range_token.to_string(),
                    value: r.nominal,
                    unit: "OHM".to_string(),
                    freq_hz: 0.0,
                    range_lock_from: r.range_lock_from,
                    custom_ref_uncert_ppm: None,
                    dmm_range_override: None,
                    samples_override: None,
                    reject_override: None,
                    nplc_override: None,
                    aper_override: None,
                    soak_delay_secs: None,
                    detector_override: PointDetectorChoice::Auto,
                    max_retries: default_point_retries(),
                    gate_before: None,
                    wiring_group: None,
                    parallel_triggers: Vec::new(),
                    sense_mode: SenseModeChoice::Auto,
                    mil6010b_override: None,
                    source_footprint_id: None,
                    zero_null_action: Default::default(),
                });
            }
            out.extend(
                crate::manual_specs::zero_verify_points_for_function("OHM2W")
                    .into_iter()
                    .map(map_aligned),
            );
            for r in OHM_3_16 {
                out.push(EditableTestPoint {
                    enabled: true,
                    function: "OHM2W".to_string(),
                    range_token: r.range_token.to_string(),
                    value: r.nominal,
                    unit: "OHM".to_string(),
                    freq_hz: 0.0,
                    range_lock_from: r.range_lock_from,
                    custom_ref_uncert_ppm: None,
                    dmm_range_override: None,
                    samples_override: None,
                    reject_override: None,
                    nplc_override: None,
                    aper_override: None,
                    soak_delay_secs: None,
                    detector_override: PointDetectorChoice::Auto,
                    max_retries: default_point_retries(),
                    gate_before: None,
                    wiring_group: None,
                    parallel_triggers: Vec::new(),
                    sense_mode: SenseModeChoice::Auto,
                    mil6010b_override: None,
                    source_footprint_id: None,
                    zero_null_action: Default::default(),
                });
            }
            for r in ACV_3_23 {
                out.push(EditableTestPoint {
                    enabled: true,
                    function: "ACV".to_string(),
                    range_token: r.range_token.to_string(),
                    value: r.nominal,
                    unit: "V".to_string(),
                    freq_hz: r.freq_hz,
                    range_lock_from: r.range_lock_from,
                    custom_ref_uncert_ppm: None,
                    dmm_range_override: None,
                    samples_override: None,
                    reject_override: None,
                    nplc_override: None,
                    aper_override: None,
                    soak_delay_secs: None,
                    detector_override: PointDetectorChoice::Auto,
                    max_retries: default_point_retries(),
                    gate_before: None,
                    wiring_group: None,
                    parallel_triggers: Vec::new(),
                    sense_mode: SenseModeChoice::Auto,
                    mil6010b_override: None,
                    source_footprint_id: None,
                    zero_null_action: Default::default(),
                });
            }
            let dci_zeroes = crate::manual_specs::zero_verify_points_for_function("DCI");
            let mut emitted_dci_zero_ranges: Vec<&str> = Vec::new();
            for r in DCI_VERIFY {
                if !emitted_dci_zero_ranges.contains(&r.range_token) {
                    emitted_dci_zero_ranges.push(r.range_token);
                    if let Some(zp) = dci_zeroes.iter().find(|z| z.range_token == r.range_token) {
                        out.push(map_aligned(*zp));
                    }
                }
                out.push(EditableTestPoint {
                    enabled: true,
                    function: "DCI".to_string(),
                    range_token: r.range_token.to_string(),
                    value: r.nominal,
                    unit: "A".to_string(),
                    freq_hz: 0.0,
                    range_lock_from: r.range_lock_from,
                    custom_ref_uncert_ppm: None,
                    dmm_range_override: None,
                    samples_override: None,
                    reject_override: None,
                    nplc_override: None,
                    aper_override: None,
                    soak_delay_secs: None,
                    detector_override: PointDetectorChoice::Auto,
                    max_retries: default_point_retries(),
                    gate_before: None,
                    wiring_group: None,
                    parallel_triggers: Vec::new(),
                    sense_mode: SenseModeChoice::Auto,
                    mil6010b_override: None,
                    source_footprint_id: None,
                    zero_null_action: Default::default(),
                });
            }
            for r in ACI_VERIFY {
                out.push(EditableTestPoint {
                    enabled: true,
                    function: "ACI".to_string(),
                    range_token: r.range_token.to_string(),
                    value: r.nominal,
                    unit: "A".to_string(),
                    freq_hz: r.freq_hz,
                    range_lock_from: r.range_lock_from,
                    custom_ref_uncert_ppm: None,
                    dmm_range_override: None,
                    samples_override: None,
                    reject_override: None,
                    nplc_override: None,
                    aper_override: None,
                    soak_delay_secs: None,
                    detector_override: PointDetectorChoice::Auto,
                    max_retries: default_point_retries(),
                    gate_before: None,
                    wiring_group: None,
                    parallel_triggers: Vec::new(),
                    sense_mode: SenseModeChoice::Auto,
                    mil6010b_override: None,
                    source_footprint_id: None,
                    zero_null_action: Default::default(),
                });
            }
            insert_required_protocol_gates(out)
        }
    }
}

/// Backfills any missing standard function suites (such as `OHM2W`) and missing `1 kV` rows
/// into an existing custom point table (e.g. migrated from an older `.local.json` file)
/// without modifying any existing user-edited rows.
pub fn backfill_missing_custom_point_functions(
    points: &mut Vec<EditableTestPoint>,
    profile: VerificationPointProfile,
) {
    if points.is_empty() {
        return;
    }
    let initial_len = points.len();
    let is_datron_table = points
        .iter()
        .any(|p| p.range_token.starts_with('R') && p.range_token.len() == 2);
    let defaults = if is_datron_table {
        default_editable_points_for_datron_profile(
            pandora_instruments::DatronModel::Datron4808,
            crate::datron_specs::DatronSpecInterval::Days90,
            profile,
            true,
        )
    } else {
        default_editable_points_for_profile(profile)
    };
    for fn_code in ["DCV", "OHM", "OHM2W", "ACV", "DCI", "ACI"] {
        let has_fn = points
            .iter()
            .any(|p| p.function.trim().eq_ignore_ascii_case(fn_code));
        if !has_fn {
            points.extend(
                defaults
                    .iter()
                    .filter(|p| p.function.trim().eq_ignore_ascii_case(fn_code))
                    .cloned(),
            );
        }
    }
    // Backfill 1 kV DCV/ACV rows only when migrating a full saved factory table (`initial_len >= 40`),
    // never modifying a small user-curated custom subset.
    if initial_len >= 40 {
        for fn_code in ["DCV", "ACV"] {
            let has_fn = points
                .iter()
                .any(|p| p.function.trim().eq_ignore_ascii_case(fn_code));
            let has_1kv = points
                .iter()
                .any(|p| p.function.trim().eq_ignore_ascii_case(fn_code) && p.value.abs() >= 950.0);
            if has_fn && !has_1kv {
                points.extend(
                    defaults
                        .iter()
                        .filter(|p| {
                            p.function.trim().eq_ignore_ascii_case(fn_code)
                                && (p.range_token.eq_ignore_ascii_case("DC1100V")
                                    || p.range_token.eq_ignore_ascii_case("AC1100V")
                                    || p.range_token.eq_ignore_ascii_case("R8"))
                                && p.value.abs() >= 950.0
                        })
                        .cloned(),
                );
            }
        }
    }
}

fn sample_std_dev(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let mean = values.iter().sum::<f64>() / (values.len() as f64);
    let ssd: f64 = values.iter().map(|&v| (v - mean) * (v - mean)).sum();
    (ssd / ((values.len() - 1) as f64)).sqrt()
}

/// Aggregated lab environmental summary (`T`, `RH`, `P`) captured across a calibration session.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LabEnvSummary {
    pub mean_temp_c: f64,
    pub min_temp_c: f64,
    pub max_temp_c: f64,
    #[serde(default)]
    pub std_temp_c: f64,
    pub mean_rh_pct: f64,
    #[serde(default)]
    pub std_rh_pct: f64,
    pub mean_pressure_hpa: f64,
    #[serde(default)]
    pub std_pressure_hpa: f64,
    pub sample_count: usize,
}

impl LabEnvSummary {
    /// Aggregates `env_temp_c`, `env_rh_pct`, and `env_pressure_hpa` (including per-sample vectors when recorded)
    /// across completed `RangePointResult`s.
    pub fn from_results(results: &[RangePointResult]) -> Option<Self> {
        let mut temps = Vec::new();
        let mut rhs = Vec::new();
        let mut pressures = Vec::new();
        for r in results {
            if !r.env_temp_samples_c.is_empty() {
                temps.extend(
                    r.env_temp_samples_c
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite()),
                );
            } else if let Some(t) = r.env_temp_c.filter(|v| v.is_finite()) {
                temps.push(t);
            }
            if !r.env_rh_samples_pct.is_empty() {
                rhs.extend(
                    r.env_rh_samples_pct
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite()),
                );
            } else if let Some(rh) = r.env_rh_pct.filter(|v| v.is_finite()) {
                rhs.push(rh);
            }
            if !r.env_pressure_samples_hpa.is_empty() {
                pressures.extend(
                    r.env_pressure_samples_hpa
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite()),
                );
            } else if let Some(p) = r.env_pressure_hpa.filter(|v| v.is_finite()) {
                pressures.push(p);
            }
        }
        if temps.is_empty() {
            return None;
        }
        let n = temps.len();
        let mean_temp_c = temps.iter().sum::<f64>() / (n as f64);
        let min_temp_c = temps.iter().copied().fold(f64::INFINITY, f64::min);
        let max_temp_c = temps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let std_temp_c = sample_std_dev(&temps);
        let mean_rh_pct = if rhs.is_empty() {
            0.0
        } else {
            rhs.iter().sum::<f64>() / (rhs.len() as f64)
        };
        let std_rh_pct = sample_std_dev(&rhs);
        let mean_pressure_hpa = if pressures.is_empty() {
            0.0
        } else {
            pressures.iter().sum::<f64>() / (pressures.len() as f64)
        };
        let std_pressure_hpa = sample_std_dev(&pressures);
        Some(Self {
            mean_temp_c,
            min_temp_c,
            max_temp_c,
            std_temp_c,
            mean_rh_pct,
            std_rh_pct,
            mean_pressure_hpa,
            std_pressure_hpa,
            sample_count: n,
        })
    }
}

/// External standards & transfer setup uncertainties used in `OperationMode::ExtendedCalibration`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtendedStandardsConfig {
    /// Use Fluke 752A Reference Divider (`10:1` at 100 V, `100:1` at 1000 V) + 3458A / null-meter for HV DCV.
    pub use_752a_hv_dcv: bool,
    /// Combined reference uncertainty (ppm) of `752A` + `10 V` standard on 100 V / 1000 V DCV.
    pub dcv_752a_uncert_ppm: f64,
    /// Use Fluke 5790A AC Measurement Standard for ACV verification (enables up to `1000 V` ACV).
    pub use_5790a_acv: bool,
    /// Reference transfer uncertainty (ppm) of `5790A` at midband ACV (1 kHz).
    pub acv_5790a_uncert_ppm: f64,
    /// Use characterized fixed standard resistors / current shunts (`A40B` / `742A`) for DCI & ACI.
    pub use_fixed_current_shunts: bool,
    /// Shunt resistance (Ohms) for high-current ranges (`> 1 A` / `5725A`).
    pub high_current_shunt_ohms: f64,
    /// Reference uncertainty (ppm) of the fixed current standard / shunt.
    pub current_shunt_uncert_ppm: f64,
}

impl Default for ExtendedStandardsConfig {
    fn default() -> Self {
        Self {
            use_752a_hv_dcv: true,
            dcv_752a_uncert_ppm: 0.8,
            use_5790a_acv: true,
            acv_5790a_uncert_ppm: 24.0,
            use_fixed_current_shunts: true,
            high_current_shunt_ohms: 0.1,
            current_shunt_uncert_ppm: 15.0,
        }
    }
}

fn default_cal_10k_delay_secs() -> f64 {
    0.2
}

/// Parameters for `OperationMode::ArtifactAdjustment3458A` (`CAL 0`, `CAL <10V>`, `CAL <10k>`, `SCAL`, `CALSTR`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact3458AConfig {
    pub cal_zero_front: bool,
    pub cal_zero_rear: bool,
    pub cal_10v_enabled: bool,
    pub exact_10v: f64,
    pub cal_10k_enabled: bool,
    pub exact_10k_ohm: f64,
    /// Offset compensation state (`OCOMP ON` / `OCOMP OFF`) always sent before `CAL 10000`. Default = `true` (`ON`).
    #[serde(default = "default_true")]
    pub cal_10k_ocomp_on: bool,
    /// Settling delay (`DELAY <x.x>` in seconds) always sent before `CAL 10000`. Default = `0.2` s.
    #[serde(default = "default_cal_10k_delay_secs")]
    pub cal_10k_delay_secs: f64,
    /// `03458-90017` p. 32 Line A: Frequency adjustment (`3 V rms`, `100 kHz` -> `SCAL 1E5`).
    #[serde(default)]
    pub scal_freq_1e5_enabled: bool,
    /// `03458-90017` p. 32 Lines B–D: 10 V AC range (`3 V rms` @ `100 kHz`, `2 MHz`, `8 MHz` -> `SCAL 10`).
    #[serde(default)]
    pub scal_10v_enabled: bool,
    /// `03458-90017` p. 32 Lines E–F: 1 V AC range (`1 V rms` @ `100 kHz`, `8 MHz` -> `SCAL 1`).
    #[serde(default)]
    pub scal_1v_enabled: bool,
    /// `03458-90017` p. 32 Lines G–H: 100 mV AC range (`100 mV rms` @ `100 kHz`, `8 MHz` -> `SCAL .1`).
    #[serde(default)]
    pub scal_100mv_enabled: bool,
    pub run_acal_all_after: bool,
    pub security_code: String,
    pub calstr_stamp: String,
}

impl Default for Artifact3458AConfig {
    fn default() -> Self {
        Self {
            cal_zero_front: true,
            cal_zero_rear: false,
            cal_10v_enabled: true,
            exact_10v: 10.000_000,
            cal_10k_enabled: true,
            exact_10k_ohm: 10_000.000,
            cal_10k_ocomp_on: true,
            cal_10k_delay_secs: 0.2,
            scal_freq_1e5_enabled: false,
            scal_10v_enabled: false,
            scal_1v_enabled: false,
            scal_100mv_enabled: false,
            run_acal_all_after: true,
            security_code: "3458".to_string(),
            calstr_stamp: String::new(),
        }
    }
}

/// Stimulus mode for Datron / Wavetek 1281 external calibration adjustment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron1281AdjustmentMode {
    /// Automated stimulus driven by the connected bench calibrator (Fluke 57xx or Datron 4708/4808),
    /// automatically falling back to manual operator gates for external-only standards (`100 MΩ`, `1 GΩ`, shorts).
    #[default]
    CalibratorDriven,
    /// Semi-manual adjustment using external standards / manual calibrator control with an operator
    /// confirmation gate before each calibration point.
    SemiManual,
}

impl Datron1281AdjustmentMode {
    pub const ALL: [Self; 2] = [Self::CalibratorDriven, Self::SemiManual];

    pub const fn label(self) -> &'static str {
        match self {
            Self::CalibratorDriven => "Calibrator-Driven (57xx / 4808)",
            Self::SemiManual => "Semi-Manual (External Standards)",
        }
    }
}

/// One resolved Datron 1281 external calibration step (`<setup_cmd>` -> `CAL?` or `CAL? <val>`).
#[derive(Debug, Clone)]
pub struct Datron1281CalPointSpec {
    pub function: String,
    pub range_label: String,
    pub point_label: String,
    pub setup_cmd: String,
    /// `None` => bare `CAL?` (zero/short); `Some(v)` => `CAL? <v>` (signed for DCV/DCI, positive RMS for ACV/ACI/Ohms).
    pub cal_value: Option<f64>,
    /// Stimulus value for Calibrator-Driven sourcing (`0.0` for short/zero, signed for DC, RMS for AC).
    pub source_value: f64,
    /// Stimulus frequency in Hz (`0.0` for DC / Ohms).
    pub source_freq_hz: f64,
    /// True when this step requires manual external standard / shorting plug even in Calibrator-Driven mode.
    pub manual_only: bool,
    /// True when stimulus uses the AUX / Current input terminals rather than HI/LO voltage/ohms terminals.
    pub uses_aux_current_terminals: bool,
    /// True when stimulus exceeds 100 V (requires HV interlock authorization).
    pub requires_hv: bool,
}

/// Parameters for Datron / Wavetek 1281 External Calibration & Selfcal (`ENBCAL EXTNL|SELF|SPECIAL`,
/// `CAL?`, `SRCE_CAL?`, `*CAL?`, `CLRMEM SELF`, `EXITCAL "<date>"`, `SELFCORR`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactDatron1281Config {
    /// Pre-start stimulus mode: Calibrator-Driven (57xx / 4808) vs Semi-Manual (external standards).
    #[serde(default)]
    pub mode: Datron1281AdjustmentMode,
    /// Datron 1281 `ENBCAL` passnumber (`0..999999`, optional unless `LOCK NUM_ON` is active).
    pub passnumber: String,
    /// Optional 8-character calibration date stamp for quoted `EXITCAL "<date>"` (e.g. `"122827"`).
    #[serde(default)]
    pub cal_due_date_stamp: String,
    /// Execute internal Selfcal (`ENBCAL SELF` -> `*CAL?`) before external standards.
    #[serde(default)]
    pub run_selfcal_before: bool,
    /// Front-terminal 4-wire low-thermal short (DCV/Ohms zero).
    #[serde(default = "default_true")]
    pub zero_front: bool,
    /// Rear Channel A 4-wire low-thermal short (`INPUT CH_A`, Option 40).
    #[serde(default)]
    pub zero_rear_ch_a: bool,
    /// Rear Channel B 4-wire low-thermal short (`INPUT CH_B`, Option 40).
    #[serde(default)]
    pub zero_rear_ch_b: bool,

    // --- DCV per-range matrix (5 ranges x 3 pts: Zero, +FR, -FR; nominal 100% FR defaults, editable) ---
    #[serde(default)]
    pub cal_dcv_100mv_enabled: bool,
    #[serde(default = "default_d1281_0p1")]
    pub exact_dcv_100mv: f64,
    #[serde(default)]
    pub cal_dcv_1v_enabled: bool,
    #[serde(default = "default_d1281_1p0")]
    pub exact_dcv_1v: f64,
    /// Primary 10 V DC external standard (`DCV 10` -> `CAL? ±<exact_10v>`).
    #[serde(default = "default_true")]
    pub cal_10v_enabled: bool,
    pub exact_10v: f64,
    #[serde(default)]
    pub cal_dcv_100v_enabled: bool,
    #[serde(default = "default_d1281_100p0")]
    pub exact_dcv_100v: f64,
    #[serde(default)]
    pub cal_dcv_1000v_enabled: bool,
    #[serde(default = "default_d1281_1000p0")]
    pub exact_dcv_1000v: f64,

    // --- ACV per-range matrix (5 ranges: LF 1 kHz Zero + LF 1 kHz FR + HF 60 kHz / 30 kHz FR) ---
    #[serde(default)]
    pub cal_acv_100mv_enabled: bool,
    #[serde(default = "default_d1281_0p1")]
    pub exact_acv_100mv: f64,
    #[serde(default)]
    pub cal_acv_1v_enabled: bool,
    #[serde(default = "default_d1281_1p0")]
    pub exact_acv_1v: f64,
    /// 10 V RMS ACV external standard (`ACV 10,RESL6,ACCP,FILT100HZ,TFER_ON`).
    #[serde(default)]
    pub cal_acv_10v_enabled: bool,
    pub exact_acv_10v: f64,
    pub acv_10v_freq_hz: f64,
    #[serde(default)]
    pub cal_acv_100v_enabled: bool,
    #[serde(default = "default_d1281_100p0")]
    pub exact_acv_100v: f64,
    #[serde(default)]
    pub cal_acv_1000v_enabled: bool,
    /// 1000 V ACV LF target (default `1000.0 V @ 1 kHz`, user-editable).
    #[serde(default = "default_d1281_1000p0")]
    pub exact_acv_1000v_lf: f64,
    /// 1000 V ACV HF target (default `500.0 V @ 30 kHz`, below 3e7 V·Hz ceiling, user-editable).
    #[serde(default = "default_d1281_500p0")]
    pub exact_acv_1000v_hf: f64,
    /// Include HF flatness points (60 kHz on 100 mV..100 V; 30 kHz on 1000 V) for enabled ACV ranges.
    #[serde(default = "default_true")]
    pub cal_acv_include_hf: bool,

    // --- Resistance: TruΩ (10 Ω default + optional 100 Ω..100 kΩ), Normal OHMS (100 Ω..10 MΩ), HI_OHMS (100 MΩ, 1 GΩ) ---
    /// 10 Ω TruΩ standard (`TRUE_OHMS 10,RESL7,FAST_OFF,FILT_ON`).
    #[serde(default)]
    pub cal_10_ohm_enabled: bool,
    pub exact_10_ohm: f64,
    /// Optional checkbox: also calibrate `TRUE_OHMS` on `100 Ω..100 kΩ` individually (normally covered by Normal Ohms).
    #[serde(default)]
    pub cal_true_ohms_extended: bool,
    /// 100 Ω Normal Ohms standard (`OHMS 100,RESL7,FAST_OFF,FILT_ON,LOI_OFF,FWR`).
    #[serde(default)]
    pub cal_100_ohm_enabled: bool,
    pub exact_100_ohm: f64,
    /// 1 kΩ Normal Ohms standard (`OHMS 1000,RESL7,FAST_OFF,FILT_ON,LOI_OFF,FWR`).
    #[serde(default)]
    pub cal_1k_ohm_enabled: bool,
    pub exact_1k_ohm: f64,
    /// Primary 10 kΩ Normal Ohms standard (`OHMS 10000,RESL7,FAST_OFF,FILT_ON,LOI_OFF,FWR`).
    #[serde(default = "default_true")]
    pub cal_10k_enabled: bool,
    pub exact_10k_ohm: f64,
    /// 100 kΩ Normal Ohms standard (`OHMS 100000,RESL7,FAST_OFF,FILT_ON,LOI_OFF,FWR`).
    #[serde(default)]
    pub cal_100k_ohm_enabled: bool,
    pub exact_100k_ohm: f64,
    /// 1 MΩ Normal Ohms standard (`OHMS 1E6,RESL7,FAST_OFF,FILT_ON,LOI_OFF,FWR`).
    #[serde(default)]
    pub cal_1m_ohm_enabled: bool,
    pub exact_1m_ohm: f64,
    /// 10 MΩ Normal Ohms standard (`OHMS 1E7,RESL7,FAST_OFF,FILT_ON,LOI_OFF,FWR`).
    #[serde(default)]
    pub cal_10m_ohm_enabled: bool,
    pub exact_10m_ohm: f64,
    /// 100 MΩ High-Ohms external standard (`HI_OHMS 1E8,FILT_ON,RESL6,FWR`).
    #[serde(default)]
    pub cal_100m_ohm_enabled: bool,
    #[serde(default = "default_d1281_100m_ohm")]
    pub exact_100m_ohm: f64,
    /// 1 GΩ High-Ohms external standard (`HI_OHMS 1E9,FILT_ON,RESL6,FWR`).
    #[serde(default)]
    pub cal_1g_ohm_enabled: bool,
    #[serde(default = "default_d1281_1g_ohm")]
    pub exact_1g_ohm: f64,

    // --- DCI per-range matrix (5 ranges x 3 pts: Zero, +FR, -FR; AUX terminals) ---
    #[serde(default)]
    pub cal_dci_100ua_enabled: bool,
    #[serde(default = "default_d1281_100ua")]
    pub exact_dci_100ua: f64,
    #[serde(default)]
    pub cal_dci_1ma_enabled: bool,
    #[serde(default = "default_d1281_1ma")]
    pub exact_dci_1ma: f64,
    /// 10 mA DCI range (`DCI 0.01,RESL6,FAST_OFF,FILT_ON`).
    #[serde(default)]
    pub cal_dci_10ma_enabled: bool,
    pub exact_dci_10ma: f64,
    #[serde(default)]
    pub cal_dci_100ma_enabled: bool,
    #[serde(default = "default_d1281_100ma")]
    pub exact_dci_100ma: f64,
    #[serde(default)]
    pub cal_dci_1a_enabled: bool,
    #[serde(default = "default_d1281_1p0")]
    pub exact_dci_1a: f64,

    // --- ACI per-range matrix (5 ranges: LF 300 Hz Zero + LF 300 Hz FR + HF 5 kHz FR; AUX terminals) ---
    #[serde(default)]
    pub cal_aci_100ua_enabled: bool,
    #[serde(default = "default_d1281_100ua")]
    pub exact_aci_100ua: f64,
    #[serde(default)]
    pub cal_aci_1ma_enabled: bool,
    #[serde(default = "default_d1281_1ma")]
    pub exact_aci_1ma: f64,
    /// 10 mA RMS ACI range (`ACI 0.01,RESL5,ACCP,FILT100HZ`).
    #[serde(default)]
    pub cal_aci_10ma_enabled: bool,
    pub exact_aci_10ma: f64,
    pub aci_10ma_freq_hz: f64,
    #[serde(default)]
    pub cal_aci_100ma_enabled: bool,
    #[serde(default = "default_d1281_100ma")]
    pub exact_aci_100ma: f64,
    #[serde(default)]
    pub cal_aci_1a_enabled: bool,
    #[serde(default = "default_d1281_1p0")]
    pub exact_aci_1a: f64,
    /// Include 5 kHz HF points for enabled ACI ranges.
    #[serde(default = "default_true")]
    pub cal_aci_include_hf: bool,

    // --- Post-External Internal Characterization & Selfcal Chain ---
    /// Run Datron 1271/1281 **Special Internal** calibration (`ENBCAL SPECIAL` -> `CHSE? ADC/DAC/FREQ` / `LINEF` / `CLRMEM SELF` -> `EXITCAL` -> optional `SRCE_CAL?` / `*CAL?`).
    #[serde(default)]
    pub run_special_internal: bool,
    /// Trigger A-D converter multi-resolution special calibration (`CHSE? ADC`) during Special Internal Cal.
    #[serde(default = "default_true")]
    pub special_chse_adc: bool,
    /// Trigger analog-output DAC special calibration (`CHSE? DAC`; requires analog output looped to input).
    #[serde(default)]
    pub special_chse_dac: bool,
    /// Trigger frequency counter special calibration (`CHSE? FREQ`; requires AC option & external ref).
    #[serde(default)]
    pub special_chse_freq: bool,
    /// Optional mains line-frequency synchronization (`Some(50)` or `Some(60)`) under `ENBCAL SPECIAL`.
    #[serde(default)]
    pub special_line_freq_hz: Option<u8>,
    /// Explicit opt-in: clear Selfcal memory (`ENBCAL SPECIAL` -> `CLRMEM SELF`) before `SRCE_CAL?`. Unchecked by default.
    #[serde(default)]
    pub clear_selfcal_memory: bool,
    /// Run internal source characterization (`ENBCAL EXTNL` -> `SRCE_CAL?`, ~10-12 min) after external standards.
    #[serde(default)]
    pub run_source_cal: bool,
    /// Execute internal Selfcal (`ENBCAL SELF` -> `*CAL?`) after external standard steps.
    #[serde(default = "default_true")]
    pub run_selfcal_after: bool,
    /// Ensure internal Selfcal corrections are enabled (`SELFCORR ON`) on completion.
    #[serde(default = "default_true")]
    pub enable_selfcorr_after: bool,
    /// Optional audit note recorded in the pre/post-adjustment backup JSON.
    #[serde(default)]
    pub cal_notes_stamp: String,
}

fn default_d1281_0p1() -> f64 {
    0.1
}
fn default_d1281_1p0() -> f64 {
    1.0
}
fn default_d1281_100p0() -> f64 {
    100.0
}
fn default_d1281_500p0() -> f64 {
    500.0
}
fn default_d1281_1000p0() -> f64 {
    1000.0
}
fn default_d1281_100m_ohm() -> f64 {
    100_000_000.0
}
fn default_d1281_1g_ohm() -> f64 {
    1_000_000_000.0
}
fn default_d1281_100ua() -> f64 {
    0.000_1
}
fn default_d1281_1ma() -> f64 {
    0.001
}
fn default_d1281_100ma() -> f64 {
    0.1
}

impl Default for ArtifactDatron1281Config {
    fn default() -> Self {
        Self {
            mode: Datron1281AdjustmentMode::CalibratorDriven,
            passnumber: "1281".to_string(),
            cal_due_date_stamp: String::new(),
            run_selfcal_before: false,
            zero_front: true,
            zero_rear_ch_a: false,
            zero_rear_ch_b: false,
            cal_dcv_100mv_enabled: false,
            exact_dcv_100mv: 0.100_000_0,
            cal_dcv_1v_enabled: false,
            exact_dcv_1v: 1.000_000_0,
            cal_10v_enabled: true,
            exact_10v: 10.000_000,
            cal_dcv_100v_enabled: false,
            exact_dcv_100v: 100.000_00,
            cal_dcv_1000v_enabled: false,
            exact_dcv_1000v: 1_000.0,
            cal_acv_100mv_enabled: false,
            exact_acv_100mv: 0.100_000_0,
            cal_acv_1v_enabled: false,
            exact_acv_1v: 1.000_000_0,
            cal_acv_10v_enabled: false,
            exact_acv_10v: 10.000_000,
            acv_10v_freq_hz: 1_000.0,
            cal_acv_100v_enabled: false,
            exact_acv_100v: 100.000_00,
            cal_acv_1000v_enabled: false,
            exact_acv_1000v_lf: 1_000.0,
            exact_acv_1000v_hf: 500.0,
            cal_acv_include_hf: true,
            cal_10_ohm_enabled: false,
            exact_10_ohm: 10.000_000,
            cal_true_ohms_extended: false,
            cal_100_ohm_enabled: false,
            exact_100_ohm: 100.000_00,
            cal_1k_ohm_enabled: false,
            exact_1k_ohm: 1_000.000_0,
            cal_10k_enabled: true,
            exact_10k_ohm: 10_000.000_0,
            cal_100k_ohm_enabled: false,
            exact_100k_ohm: 100_000.0,
            cal_1m_ohm_enabled: false,
            exact_1m_ohm: 1_000_000.0,
            cal_10m_ohm_enabled: false,
            exact_10m_ohm: 10_000_000.0,
            cal_100m_ohm_enabled: false,
            exact_100m_ohm: 100_000_000.0,
            cal_1g_ohm_enabled: false,
            exact_1g_ohm: 1_000_000_000.0,
            cal_dci_100ua_enabled: false,
            exact_dci_100ua: 0.000_100_00,
            cal_dci_1ma_enabled: false,
            exact_dci_1ma: 0.001_000_00,
            cal_dci_10ma_enabled: false,
            exact_dci_10ma: 0.010_000_00,
            cal_dci_100ma_enabled: false,
            exact_dci_100ma: 0.100_000_00,
            cal_dci_1a_enabled: false,
            exact_dci_1a: 1.000_000_00,
            cal_aci_100ua_enabled: false,
            exact_aci_100ua: 0.000_100_00,
            cal_aci_1ma_enabled: false,
            exact_aci_1ma: 0.001_000_00,
            cal_aci_10ma_enabled: false,
            exact_aci_10ma: 0.010_000_00,
            aci_10ma_freq_hz: 300.0,
            cal_aci_100ma_enabled: false,
            exact_aci_100ma: 0.100_000_00,
            cal_aci_1a_enabled: false,
            exact_aci_1a: 1.000_000_00,
            cal_aci_include_hf: true,
            run_special_internal: false,
            special_chse_adc: true,
            special_chse_dac: false,
            special_chse_freq: false,
            special_line_freq_hz: None,
            clear_selfcal_memory: false,
            run_source_cal: false,
            run_selfcal_after: true,
            enable_selfcorr_after: true,
            cal_notes_stamp: String::new(),
        }
    }
}

impl ArtifactDatron1281Config {
    /// Expands all enabled Datron 1281 external calibration ranges into ordered stimulus/query points.
    pub fn planned_external_points(&self) -> Vec<Datron1281CalPointSpec> {
        let mut pts = Vec::new();
        let is_manual = self.mode == Datron1281AdjustmentMode::SemiManual;

        // 1. DCV (5 ranges: Zero, +FR, -FR)
        let dcv_ranges = [
            (
                self.cal_dcv_100mv_enabled,
                "0.1",
                "100 mV",
                self.exact_dcv_100mv,
                false,
            ),
            (
                self.cal_dcv_1v_enabled,
                "1",
                "1 V",
                self.exact_dcv_1v,
                false,
            ),
            (self.cal_10v_enabled, "10", "10 V", self.exact_10v, false),
            (
                self.cal_dcv_100v_enabled,
                "100",
                "100 V",
                self.exact_dcv_100v,
                false,
            ),
            (
                self.cal_dcv_1000v_enabled,
                "1000",
                "1000 V",
                self.exact_dcv_1000v,
                true,
            ),
        ];
        for (en, rng_tok, lbl, val, hv) in dcv_ranges {
            if !en {
                continue;
            }
            let setup = format!("DCV {rng_tok},RESL7,FAST_OFF,FILT_ON");
            let v = val.abs();
            pts.push(Datron1281CalPointSpec {
                function: "DCV".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("DCV {lbl} Zero"),
                setup_cmd: setup.clone(),
                cal_value: None,
                source_value: 0.0,
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: false,
                requires_hv: false,
            });
            pts.push(Datron1281CalPointSpec {
                function: "DCV".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("DCV {lbl} +{v:.6} V"),
                setup_cmd: setup.clone(),
                cal_value: Some(v),
                source_value: v,
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: false,
                requires_hv: hv || v > 100.0,
            });
            pts.push(Datron1281CalPointSpec {
                function: "DCV".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("DCV {lbl} -{v:.6} V"),
                setup_cmd: setup,
                cal_value: Some(-v),
                source_value: -v,
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: false,
                requires_hv: hv || v > 100.0,
            });
        }

        // 2. ACV (5 ranges: LF 1 kHz Zero + LF 1 kHz FR + HF 60 kHz / 30 kHz FR; TFER_ON + RESL6)
        let acv_ranges = [
            (
                self.cal_acv_100mv_enabled,
                "0.1",
                "100 mV",
                0.01,
                self.exact_acv_100mv,
                1_000.0,
                self.exact_acv_100mv,
                60_000.0,
                false,
            ),
            (
                self.cal_acv_1v_enabled,
                "1",
                "1 V",
                0.01,
                self.exact_acv_1v,
                1_000.0,
                self.exact_acv_1v,
                60_000.0,
                false,
            ),
            (
                self.cal_acv_10v_enabled,
                "10",
                "10 V",
                0.1,
                self.exact_acv_10v,
                self.acv_10v_freq_hz.max(100.0),
                self.exact_acv_10v,
                60_000.0,
                false,
            ),
            (
                self.cal_acv_100v_enabled,
                "100",
                "100 V",
                1.0,
                self.exact_acv_100v,
                1_000.0,
                self.exact_acv_100v,
                60_000.0,
                false,
            ),
            (
                self.cal_acv_1000v_enabled,
                "1000",
                "1000 V",
                10.0,
                self.exact_acv_1000v_lf,
                1_000.0,
                self.exact_acv_1000v_hf,
                30_000.0,
                true,
            ),
        ];
        for (en, rng_tok, lbl, z_val, lf_val, lf_hz, hf_val, hf_hz, hv) in acv_ranges {
            if !en {
                continue;
            }
            let setup = format!("ACV {rng_tok},RESL6,ACCP,FILT100HZ,TFER_ON");
            pts.push(Datron1281CalPointSpec {
                function: "ACV".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("ACV {lbl} LF Zero ({z_val:.4} V @ {lf_hz:.0} Hz)"),
                setup_cmd: setup.clone(),
                cal_value: Some(z_val),
                source_value: z_val,
                source_freq_hz: lf_hz,
                manual_only: is_manual,
                uses_aux_current_terminals: false,
                requires_hv: false,
            });
            pts.push(Datron1281CalPointSpec {
                function: "ACV".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("ACV {lbl} LF Gain ({lf_val:.5} V @ {lf_hz:.0} Hz)"),
                setup_cmd: setup.clone(),
                cal_value: Some(lf_val.abs()),
                source_value: lf_val.abs(),
                source_freq_hz: lf_hz,
                manual_only: is_manual,
                uses_aux_current_terminals: false,
                requires_hv: hv || lf_val.abs() > 100.0,
            });
            if self.cal_acv_include_hf {
                pts.push(Datron1281CalPointSpec {
                    function: "ACV".to_string(),
                    range_label: lbl.to_string(),
                    point_label: format!(
                        "ACV {lbl} HF Gain ({hf_val:.5} V @ {:.0} kHz)",
                        hf_hz / 1_000.0
                    ),
                    setup_cmd: setup,
                    cal_value: Some(hf_val.abs()),
                    source_value: hf_val.abs(),
                    source_freq_hz: hf_hz,
                    manual_only: is_manual,
                    uses_aux_current_terminals: false,
                    requires_hv: hv || hf_val.abs() > 100.0,
                });
            }
        }

        // 3. Normal Ohms 4W (100 Ω..10 MΩ via OHMS <rng>,RESL7,FAST_OFF,FILT_ON,LOI_OFF,FWR)
        let normal_ohms = [
            (self.cal_100_ohm_enabled, "100", "100 Ω", self.exact_100_ohm),
            (self.cal_1k_ohm_enabled, "1000", "1 kΩ", self.exact_1k_ohm),
            (self.cal_10k_enabled, "10000", "10 kΩ", self.exact_10k_ohm),
            (
                self.cal_100k_ohm_enabled,
                "100000",
                "100 kΩ",
                self.exact_100k_ohm,
            ),
            (self.cal_1m_ohm_enabled, "1E6", "1 MΩ", self.exact_1m_ohm),
            (self.cal_10m_ohm_enabled, "1E7", "10 MΩ", self.exact_10m_ohm),
        ];
        for (en, rng_tok, lbl, val) in normal_ohms {
            if !en {
                continue;
            }
            let setup = format!("OHMS {rng_tok},RESL7,FAST_OFF,FILT_ON,LOI_OFF,FWR");
            pts.push(Datron1281CalPointSpec {
                function: "OHMS".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("OHMS {lbl} Zero"),
                setup_cmd: setup.clone(),
                cal_value: None,
                source_value: 0.0,
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: false,
                requires_hv: false,
            });
            pts.push(Datron1281CalPointSpec {
                function: "OHMS".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("OHMS {lbl} ({val:.4} Ω)"),
                setup_cmd: setup,
                cal_value: Some(val.abs()),
                source_value: val.abs(),
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: false,
                requires_hv: false,
            });
        }

        // 4. TruΩ (10 Ω default + optional 100 Ω..100 kΩ)
        let mut true_ohms_list: Vec<(bool, &str, &str, f64)> =
            vec![(self.cal_10_ohm_enabled, "10", "10 Ω", self.exact_10_ohm)];
        if self.cal_true_ohms_extended {
            true_ohms_list.extend([
                (self.cal_100_ohm_enabled, "100", "100 Ω", self.exact_100_ohm),
                (self.cal_1k_ohm_enabled, "1000", "1 kΩ", self.exact_1k_ohm),
                (self.cal_10k_enabled, "10000", "10 kΩ", self.exact_10k_ohm),
                (
                    self.cal_100k_ohm_enabled,
                    "100000",
                    "100 kΩ",
                    self.exact_100k_ohm,
                ),
            ]);
        }
        for (en, rng_tok, lbl, val) in true_ohms_list {
            if !en {
                continue;
            }
            let setup = format!("TRUE_OHMS {rng_tok},RESL7,FAST_OFF,FILT_ON");
            pts.push(Datron1281CalPointSpec {
                function: "TRUE_OHMS".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("TruΩ {lbl} Zero"),
                setup_cmd: setup.clone(),
                cal_value: None,
                source_value: 0.0,
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: false,
                requires_hv: false,
            });
            pts.push(Datron1281CalPointSpec {
                function: "TRUE_OHMS".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("TruΩ {lbl} ({val:.5} Ω)"),
                setup_cmd: setup,
                cal_value: Some(val.abs()),
                source_value: val.abs(),
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: false,
                requires_hv: false,
            });
        }

        // 5. HiΩ (100 MΩ, 1 GΩ via HI_OHMS <rng>,FILT_ON,RESL6,FWR; always external standard)
        for (en, rng_tok, lbl, val) in [
            (
                self.cal_100m_ohm_enabled,
                "1E8",
                "100 MΩ",
                self.exact_100m_ohm,
            ),
            (self.cal_1g_ohm_enabled, "1E9", "1 GΩ", self.exact_1g_ohm),
        ] {
            if !en {
                continue;
            }
            let setup = format!("HI_OHMS {rng_tok},FILT_ON,RESL6,FWR");
            pts.push(Datron1281CalPointSpec {
                function: "HI_OHMS".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("HiΩ {lbl} Zero"),
                setup_cmd: setup.clone(),
                cal_value: None,
                source_value: 0.0,
                source_freq_hz: 0.0,
                manual_only: true,
                uses_aux_current_terminals: false,
                requires_hv: false,
            });
            pts.push(Datron1281CalPointSpec {
                function: "HI_OHMS".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("HiΩ {lbl} ({val:.3E} Ω)"),
                setup_cmd: setup,
                cal_value: Some(val.abs()),
                source_value: val.abs(),
                source_freq_hz: 0.0,
                manual_only: true,
                uses_aux_current_terminals: false,
                requires_hv: false,
            });
        }

        // 6. DCI (5 ranges x 3 pts: Zero, +FR, -FR; AUX terminals)
        for (en, rng_tok, lbl, val) in [
            (
                self.cal_dci_100ua_enabled,
                "0.0001",
                "100 µA",
                self.exact_dci_100ua,
            ),
            (
                self.cal_dci_1ma_enabled,
                "0.001",
                "1 mA",
                self.exact_dci_1ma,
            ),
            (
                self.cal_dci_10ma_enabled,
                "0.01",
                "10 mA",
                self.exact_dci_10ma,
            ),
            (
                self.cal_dci_100ma_enabled,
                "0.1",
                "100 mA",
                self.exact_dci_100ma,
            ),
            (self.cal_dci_1a_enabled, "1", "1 A", self.exact_dci_1a),
        ] {
            if !en {
                continue;
            }
            let setup = format!("DCI {rng_tok},RESL6,FAST_OFF,FILT_ON");
            let v = val.abs();
            pts.push(Datron1281CalPointSpec {
                function: "DCI".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("DCI {lbl} Zero"),
                setup_cmd: setup.clone(),
                cal_value: None,
                source_value: 0.0,
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: true,
                requires_hv: false,
            });
            pts.push(Datron1281CalPointSpec {
                function: "DCI".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("DCI {lbl} +{v:.7} A"),
                setup_cmd: setup.clone(),
                cal_value: Some(v),
                source_value: v,
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: true,
                requires_hv: false,
            });
            pts.push(Datron1281CalPointSpec {
                function: "DCI".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("DCI {lbl} -{v:.7} A"),
                setup_cmd: setup,
                cal_value: Some(-v),
                source_value: -v,
                source_freq_hz: 0.0,
                manual_only: is_manual,
                uses_aux_current_terminals: true,
                requires_hv: false,
            });
        }

        // 7. ACI (5 ranges: LF 300 Hz Zero + LF 300 Hz FR + HF 5 kHz FR; AUX terminals)
        for (en, rng_tok, lbl, z_val, lf_val, lf_hz) in [
            (
                self.cal_aci_100ua_enabled,
                "0.0001",
                "100 µA",
                10e-6,
                self.exact_aci_100ua,
                300.0,
            ),
            (
                self.cal_aci_1ma_enabled,
                "0.001",
                "1 mA",
                10e-6,
                self.exact_aci_1ma,
                300.0,
            ),
            (
                self.cal_aci_10ma_enabled,
                "0.01",
                "10 mA",
                100e-6,
                self.exact_aci_10ma,
                self.aci_10ma_freq_hz.max(40.0),
            ),
            (
                self.cal_aci_100ma_enabled,
                "0.1",
                "100 mA",
                1e-3,
                self.exact_aci_100ma,
                300.0,
            ),
            (
                self.cal_aci_1a_enabled,
                "1",
                "1 A",
                10e-3,
                self.exact_aci_1a,
                300.0,
            ),
        ] {
            if !en {
                continue;
            }
            let setup = format!("ACI {rng_tok},RESL5,ACCP,FILT100HZ");
            pts.push(Datron1281CalPointSpec {
                function: "ACI".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("ACI {lbl} LF Zero ({z_val:.6} A @ {lf_hz:.0} Hz)"),
                setup_cmd: setup.clone(),
                cal_value: Some(z_val),
                source_value: z_val,
                source_freq_hz: lf_hz,
                manual_only: is_manual,
                uses_aux_current_terminals: true,
                requires_hv: false,
            });
            pts.push(Datron1281CalPointSpec {
                function: "ACI".to_string(),
                range_label: lbl.to_string(),
                point_label: format!("ACI {lbl} LF Gain ({lf_val:.6} A @ {lf_hz:.0} Hz)"),
                setup_cmd: setup.clone(),
                cal_value: Some(lf_val.abs()),
                source_value: lf_val.abs(),
                source_freq_hz: lf_hz,
                manual_only: is_manual,
                uses_aux_current_terminals: true,
                requires_hv: false,
            });
            if self.cal_aci_include_hf {
                pts.push(Datron1281CalPointSpec {
                    function: "ACI".to_string(),
                    range_label: lbl.to_string(),
                    point_label: format!("ACI {lbl} HF Gain ({lf_val:.6} A @ 5 kHz)"),
                    setup_cmd: setup,
                    cal_value: Some(lf_val.abs()),
                    source_value: lf_val.abs(),
                    source_freq_hz: 5_000.0,
                    manual_only: is_manual,
                    uses_aux_current_terminals: true,
                    requires_hv: false,
                });
            }
        }

        pts
    }
}

/// One manual per-range adjustment point for Reference DMMs & Nanovoltmeters
/// (Fluke 8508A, Keithley 2001 (+1801) & 2002, HP 34420A, Keithley 2182/A & 182, Siglent SDM3065X).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DmmManualRangePoint {
    pub enabled: bool,
    pub function: String,
    pub range_label: String,
    pub range_si: f64,
    pub exact_ref: f64,
    #[serde(default)]
    pub freq_hz: f64,
    #[serde(default)]
    pub requires_hv: bool,
    #[serde(default)]
    pub cal_cmd_hint: String,
}

/// Returns the default per-range manual adjustment matrix for a given Reference DMM.
pub fn default_manual_range_points_for(
    dmm: PrimaryReferenceDmm,
    keithley_1801: bool,
) -> Vec<DmmManualRangePoint> {
    let pt = |en: bool, f: &str, lbl: &str, r: f64, v: f64, hz: f64, hv: bool, hint: &str| {
        DmmManualRangePoint {
            enabled: en,
            function: f.to_string(),
            range_label: lbl.to_string(),
            range_si: r,
            exact_ref: v,
            freq_hz: hz,
            requires_hv: hv,
            cal_cmd_hint: hint.to_string(),
        }
    };
    match dmm {
        PrimaryReferenceDmm::Fluke8508a => vec![
            pt(
                false,
                "DCV",
                "200 mV",
                0.2,
                0.19,
                0.0,
                false,
                "DCV 0.2,RESL7; CAL?",
            ),
            pt(
                false,
                "DCV",
                "2 V",
                2.0,
                1.9,
                0.0,
                false,
                "DCV 2,RESL7; CAL?",
            ),
            pt(
                true,
                "DCV",
                "20 V",
                20.0,
                10.0,
                0.0,
                false,
                "DCV 20,RESL7; CAL?",
            ),
            pt(
                false,
                "DCV",
                "200 V",
                200.0,
                100.0,
                0.0,
                false,
                "DCV 200,RESL7; CAL?",
            ),
            pt(
                false,
                "DCV",
                "1000 V",
                1000.0,
                1000.0,
                0.0,
                true,
                "DCV 1000,RESL7; CAL?",
            ),
            pt(
                false,
                "ACV",
                "200 mV (1 kHz)",
                0.2,
                0.19,
                1000.0,
                false,
                "ACV 0.2,RESL6; CAL?",
            ),
            pt(
                false,
                "ACV",
                "2 V (1 kHz)",
                2.0,
                1.9,
                1000.0,
                false,
                "ACV 2,RESL6; CAL?",
            ),
            pt(
                false,
                "ACV",
                "20 V (1 kHz)",
                20.0,
                10.0,
                1000.0,
                false,
                "ACV 20,RESL6; CAL?",
            ),
            pt(
                false,
                "ACV",
                "200 V (1 kHz)",
                200.0,
                100.0,
                1000.0,
                false,
                "ACV 200,RESL6; CAL?",
            ),
            pt(
                false,
                "ACV",
                "1000 V (1 kHz)",
                1000.0,
                1000.0,
                1000.0,
                true,
                "ACV 1000,RESL6; CAL?",
            ),
            pt(
                false,
                "OHM",
                "2 Ω (4W)",
                2.0,
                1.0,
                0.0,
                false,
                "OHMS 2,RESL7,FOUR_WR; CAL?",
            ),
            pt(
                false,
                "OHM",
                "20 Ω (4W)",
                20.0,
                10.0,
                0.0,
                false,
                "OHMS 20,RESL7,FOUR_WR; CAL?",
            ),
            pt(
                false,
                "OHM",
                "200 Ω (4W)",
                200.0,
                100.0,
                0.0,
                false,
                "OHMS 200,RESL7,FOUR_WR; CAL?",
            ),
            pt(
                false,
                "OHM",
                "2 kΩ (4W)",
                2e3,
                1e3,
                0.0,
                false,
                "OHMS 2E3,RESL7,FOUR_WR; CAL?",
            ),
            pt(
                true,
                "OHM",
                "20 kΩ (4W)",
                20e3,
                10e3,
                0.0,
                false,
                "OHMS 20E3,RESL7,FOUR_WR; CAL?",
            ),
            pt(
                false,
                "OHM",
                "200 kΩ (4W)",
                200e3,
                100e3,
                0.0,
                false,
                "OHMS 200E3,RESL7,FOUR_WR; CAL?",
            ),
            pt(
                false,
                "OHM",
                "2 MΩ (4W)",
                2e6,
                1e6,
                0.0,
                false,
                "OHMS 2E6,RESL7,FOUR_WR; CAL?",
            ),
            pt(
                false,
                "OHM",
                "20 MΩ (4W)",
                20e6,
                10e6,
                0.0,
                false,
                "OHMS 20E6,RESL7,FOUR_WR; CAL?",
            ),
            pt(
                false,
                "DCI",
                "200 µA",
                200e-6,
                100e-6,
                0.0,
                false,
                "DCI 200E-6,RESL7; CAL?",
            ),
            pt(
                false,
                "DCI",
                "2 mA",
                2e-3,
                1e-3,
                0.0,
                false,
                "DCI 2E-3,RESL7; CAL?",
            ),
            pt(
                false,
                "DCI",
                "20 mA",
                20e-3,
                10e-3,
                0.0,
                false,
                "DCI 20E-3,RESL7; CAL?",
            ),
            pt(
                false,
                "DCI",
                "200 mA",
                200e-3,
                100e-3,
                0.0,
                false,
                "DCI 200E-3,RESL7; CAL?",
            ),
            pt(
                false,
                "DCI",
                "2 A",
                2.0,
                1.0,
                0.0,
                false,
                "DCI 2,RESL7; CAL?",
            ),
            pt(
                false,
                "DCI",
                "20 A",
                20.0,
                10.0,
                0.0,
                false,
                "DCI 20,RESL6; CAL?",
            ),
            pt(
                false,
                "ACI",
                "20 mA (1 kHz)",
                20e-3,
                10e-3,
                1000.0,
                false,
                "ACI 20E-3,RESL5; CAL?",
            ),
            pt(
                false,
                "ACI",
                "2 A (1 kHz)",
                2.0,
                1.0,
                1000.0,
                false,
                "ACI 2,RESL5; CAL?",
            ),
        ],
        PrimaryReferenceDmm::Keithley2001 => {
            let mut v = vec![
                pt(
                    false,
                    "DCV",
                    "200 mV",
                    0.2,
                    0.2,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP1",
                ),
                pt(
                    false,
                    "DCV",
                    "2 V",
                    2.0,
                    2.0,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP2",
                ),
                pt(
                    true,
                    "DCV",
                    "20 V",
                    20.0,
                    10.0,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP3",
                ),
                pt(
                    false,
                    "DCV",
                    "200 V",
                    200.0,
                    100.0,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP4",
                ),
                pt(
                    false,
                    "DCV",
                    "1000 V",
                    1000.0,
                    1000.0,
                    0.0,
                    true,
                    ":CAL:PROT:DC:STEP5",
                ),
                pt(
                    false,
                    "OHM",
                    "20 Ω (4W)",
                    20.0,
                    10.0,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP6",
                ),
                pt(
                    false,
                    "OHM",
                    "200 Ω (4W)",
                    200.0,
                    100.0,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP7",
                ),
                pt(
                    false,
                    "OHM",
                    "2 kΩ (4W)",
                    2e3,
                    1e3,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP8",
                ),
                pt(
                    true,
                    "OHM",
                    "20 kΩ (4W)",
                    20e3,
                    10e3,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP9",
                ),
                pt(
                    false,
                    "OHM",
                    "200 kΩ (4W)",
                    200e3,
                    100e3,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP10",
                ),
                pt(
                    false,
                    "OHM",
                    "2 MΩ (4W)",
                    2e6,
                    1e6,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP11",
                ),
                pt(
                    false,
                    "OHM",
                    "20 MΩ (4W)",
                    20e6,
                    10e6,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP12",
                ),
                pt(
                    false,
                    "DCI",
                    "200 µA",
                    200e-6,
                    100e-6,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP13",
                ),
                pt(
                    false,
                    "DCI",
                    "20 mA",
                    20e-3,
                    10e-3,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP14",
                ),
                pt(
                    false,
                    "DCI",
                    "2 A",
                    2.0,
                    1.0,
                    0.0,
                    false,
                    ":CAL:PROT:DC:STEP15",
                ),
                pt(
                    false,
                    "ACV",
                    "2 V (1 kHz)",
                    2.0,
                    1.0,
                    1000.0,
                    false,
                    ":CAL:PROT:AC:STEP1",
                ),
                pt(
                    false,
                    "ACV",
                    "20 V (1 kHz)",
                    20.0,
                    10.0,
                    1000.0,
                    false,
                    ":CAL:PROT:AC:STEP2",
                ),
                pt(
                    false,
                    "ACV",
                    "200 V (1 kHz)",
                    200.0,
                    100.0,
                    1000.0,
                    false,
                    ":CAL:PROT:AC:STEP3",
                ),
                pt(
                    false,
                    "ACV",
                    "750 V (1 kHz)",
                    750.0,
                    700.0,
                    1000.0,
                    true,
                    ":CAL:PROT:AC:STEP4",
                ),
            ];
            if keithley_1801 {
                v.push(pt(
                    false,
                    "DCV-1801",
                    "20 µV (1801 Preamp)",
                    20e-6,
                    10e-6,
                    0.0,
                    false,
                    ":CAL:PROT:PRE:STEP1",
                ));
                v.push(pt(
                    false,
                    "DCV-1801",
                    "200 µV (1801 Preamp)",
                    200e-6,
                    100e-6,
                    0.0,
                    false,
                    ":CAL:PROT:PRE:STEP2",
                ));
                v.push(pt(
                    false,
                    "DCV-1801",
                    "2 mV (1801 Preamp)",
                    2e-3,
                    1e-3,
                    0.0,
                    false,
                    ":CAL:PROT:PRE:STEP3",
                ));
                v.push(pt(
                    false,
                    "DCV-1801",
                    "20 mV (1801 Preamp)",
                    20e-3,
                    10e-3,
                    0.0,
                    false,
                    ":CAL:PROT:PRE:STEP4",
                ));
                v.push(pt(
                    false,
                    "DCV-1801",
                    "200 mV (1801 Preamp)",
                    200e-3,
                    100e-3,
                    0.0,
                    false,
                    ":CAL:PROT:PRE:STEP5",
                ));
            }
            v
        }
        PrimaryReferenceDmm::Keithley2002 => vec![
            pt(
                false,
                "DCV",
                "200 mV",
                0.2,
                0.2,
                0.0,
                false,
                ":CAL:PROT:DC:STEP1",
            ),
            pt(
                false,
                "DCV",
                "2 V",
                2.0,
                2.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP2",
            ),
            pt(
                true,
                "DCV",
                "20 V",
                20.0,
                10.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP3",
            ),
            pt(
                false,
                "DCV",
                "200 V",
                200.0,
                100.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP4",
            ),
            pt(
                false,
                "DCV",
                "1000 V",
                1000.0,
                1000.0,
                0.0,
                true,
                ":CAL:PROT:DC:STEP5",
            ),
            pt(
                false,
                "OHM",
                "20 Ω (4W)",
                20.0,
                10.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP6",
            ),
            pt(
                false,
                "OHM",
                "200 Ω (4W)",
                200.0,
                100.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP7",
            ),
            pt(
                false,
                "OHM",
                "2 kΩ (4W)",
                2e3,
                1e3,
                0.0,
                false,
                ":CAL:PROT:DC:STEP8",
            ),
            pt(
                true,
                "OHM",
                "20 kΩ (4W)",
                20e3,
                10e3,
                0.0,
                false,
                ":CAL:PROT:DC:STEP9",
            ),
            pt(
                false,
                "OHM",
                "200 kΩ (4W)",
                200e3,
                100e3,
                0.0,
                false,
                ":CAL:PROT:DC:STEP10",
            ),
            pt(
                false,
                "OHM",
                "2 MΩ (4W)",
                2e6,
                1e6,
                0.0,
                false,
                ":CAL:PROT:DC:STEP11",
            ),
            pt(
                false,
                "OHM",
                "20 MΩ (4W)",
                20e6,
                10e6,
                0.0,
                false,
                ":CAL:PROT:DC:STEP12",
            ),
            pt(
                false,
                "OHM",
                "200 MΩ (4W)",
                200e6,
                100e6,
                0.0,
                false,
                ":CAL:PROT:DC:STEP13",
            ),
            pt(
                false,
                "DCI",
                "200 µA",
                200e-6,
                100e-6,
                0.0,
                false,
                ":CAL:PROT:DC:STEP14",
            ),
            pt(
                false,
                "DCI",
                "20 mA",
                20e-3,
                10e-3,
                0.0,
                false,
                ":CAL:PROT:DC:STEP15",
            ),
            pt(
                false,
                "DCI",
                "2 A",
                2.0,
                1.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP16",
            ),
            pt(
                false,
                "ACV",
                "2 V (1 kHz)",
                2.0,
                1.0,
                1000.0,
                false,
                ":CAL:PROT:AC:STEP1",
            ),
            pt(
                false,
                "ACV",
                "20 V (1 kHz)",
                20.0,
                10.0,
                1000.0,
                false,
                ":CAL:PROT:AC:STEP2",
            ),
            pt(
                false,
                "ACV",
                "200 V (1 kHz)",
                200.0,
                100.0,
                1000.0,
                false,
                ":CAL:PROT:AC:STEP3",
            ),
            pt(
                false,
                "ACV",
                "750 V (1 kHz)",
                750.0,
                700.0,
                1000.0,
                true,
                ":CAL:PROT:AC:STEP4",
            ),
        ],
        PrimaryReferenceDmm::Hp34420a => vec![
            pt(
                false,
                "DCV",
                "Ch1 1 mV",
                1e-3,
                1e-3,
                0.0,
                false,
                "CONF:VOLT:DC 1E-3; CAL:VAL",
            ),
            pt(
                false,
                "DCV",
                "Ch1 10 mV",
                10e-3,
                10e-3,
                0.0,
                false,
                "CONF:VOLT:DC 1E-2; CAL:VAL",
            ),
            pt(
                false,
                "DCV",
                "Ch1 100 mV",
                0.1,
                0.1,
                0.0,
                false,
                "CONF:VOLT:DC 0.1; CAL:VAL",
            ),
            pt(
                false,
                "DCV",
                "Ch1 1 V",
                1.0,
                1.0,
                0.0,
                false,
                "CONF:VOLT:DC 1; CAL:VAL",
            ),
            pt(
                true,
                "DCV",
                "Ch1 10 V",
                10.0,
                10.0,
                0.0,
                false,
                "CONF:VOLT:DC 10; CAL:VAL",
            ),
            pt(
                false,
                "DCV",
                "Ch1 100 V",
                100.0,
                100.0,
                0.0,
                false,
                "CONF:VOLT:DC 100; CAL:VAL",
            ),
            pt(
                false,
                "DCV-CH2",
                "Ch2 10 mV",
                10e-3,
                10e-3,
                0.0,
                false,
                "ROUT:TERM FRON2; CONF:VOLT:DC 1E-2; CAL:VAL",
            ),
            pt(
                false,
                "DCV-CH2",
                "Ch2 10 V",
                10.0,
                10.0,
                0.0,
                false,
                "ROUT:TERM FRON2; CONF:VOLT:DC 10; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "1 Ω (4W)",
                1.0,
                1.0,
                0.0,
                false,
                "CONF:FRES 1; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "10 Ω (4W)",
                10.0,
                10.0,
                0.0,
                false,
                "CONF:FRES 10; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "100 Ω (4W)",
                100.0,
                100.0,
                0.0,
                false,
                "CONF:FRES 100; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "1 kΩ (4W)",
                1e3,
                1e3,
                0.0,
                false,
                "CONF:FRES 1E3; CAL:VAL",
            ),
            pt(
                true,
                "OHM",
                "10 kΩ (4W)",
                10e3,
                10e3,
                0.0,
                false,
                "CONF:FRES 10E3; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "100 kΩ (4W)",
                100e3,
                100e3,
                0.0,
                false,
                "CONF:FRES 100E3; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "1 MΩ (4W)",
                1e6,
                1e6,
                0.0,
                false,
                "CONF:FRES 1E6; CAL:VAL",
            ),
        ],
        PrimaryReferenceDmm::Keithley2182 => vec![
            pt(
                false,
                "DCV",
                "Ch1 10 mV",
                10e-3,
                10e-3,
                0.0,
                false,
                ":CAL:PROT:DC:STEP1",
            ),
            pt(
                false,
                "DCV",
                "Ch1 100 mV",
                0.1,
                0.1,
                0.0,
                false,
                ":CAL:PROT:DC:STEP2",
            ),
            pt(
                false,
                "DCV",
                "Ch1 1 V",
                1.0,
                1.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP3",
            ),
            pt(
                true,
                "DCV",
                "Ch1 10 V",
                10.0,
                10.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP4",
            ),
            pt(
                false,
                "DCV",
                "Ch1 100 V",
                100.0,
                100.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP5",
            ),
            pt(
                false,
                "DCV-CH2",
                "Ch2 100 mV",
                0.1,
                0.1,
                0.0,
                false,
                ":CAL:PROT:DC:STEP6",
            ),
            pt(
                false,
                "DCV-CH2",
                "Ch2 1 V",
                1.0,
                1.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP7",
            ),
            pt(
                false,
                "DCV-CH2",
                "Ch2 10 V",
                10.0,
                10.0,
                0.0,
                false,
                ":CAL:PROT:DC:STEP8",
            ),
        ],
        PrimaryReferenceDmm::Keithley182 => vec![
            pt(false, "DCV", "3 mV", 3e-3, 3e-3, 0.0, false, "R1X; C1X"),
            pt(false, "DCV", "30 mV", 30e-3, 30e-3, 0.0, false, "R2X; C1X"),
            pt(false, "DCV", "300 mV", 0.3, 0.3, 0.0, false, "R3X; C1X"),
            pt(false, "DCV", "3 V", 3.0, 3.0, 0.0, false, "R4X; C1X"),
            pt(true, "DCV", "30 V", 30.0, 10.0, 0.0, false, "R5X; C1X"),
        ],
        PrimaryReferenceDmm::SiglentSdm3065x => vec![
            pt(
                false,
                "DCV",
                "200 mV",
                0.2,
                0.2,
                0.0,
                false,
                "CONF:VOLT:DC 0.2; CAL:VAL",
            ),
            pt(
                false,
                "DCV",
                "2 V",
                2.0,
                2.0,
                0.0,
                false,
                "CONF:VOLT:DC 2; CAL:VAL",
            ),
            pt(
                true,
                "DCV",
                "20 V",
                20.0,
                10.0,
                0.0,
                false,
                "CONF:VOLT:DC 20; CAL:VAL",
            ),
            pt(
                false,
                "DCV",
                "200 V",
                200.0,
                100.0,
                0.0,
                false,
                "CONF:VOLT:DC 200; CAL:VAL",
            ),
            pt(
                false,
                "DCV",
                "1000 V",
                1000.0,
                1000.0,
                0.0,
                true,
                "CONF:VOLT:DC 1000; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "200 Ω (4W)",
                200.0,
                100.0,
                0.0,
                false,
                "CONF:FRES 200; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "2 kΩ (4W)",
                2e3,
                1e3,
                0.0,
                false,
                "CONF:FRES 2E3; CAL:VAL",
            ),
            pt(
                true,
                "OHM",
                "20 kΩ (4W)",
                20e3,
                10e3,
                0.0,
                false,
                "CONF:FRES 20E3; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "200 kΩ (4W)",
                200e3,
                100e3,
                0.0,
                false,
                "CONF:FRES 200E3; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "2 MΩ (4W)",
                2e6,
                1e6,
                0.0,
                false,
                "CONF:FRES 2E6; CAL:VAL",
            ),
            pt(
                false,
                "OHM",
                "10 MΩ (4W)",
                10e6,
                10e6,
                0.0,
                false,
                "CONF:FRES 10E6; CAL:VAL",
            ),
            pt(
                false,
                "DCI",
                "200 µA",
                200e-6,
                100e-6,
                0.0,
                false,
                "CONF:CURR:DC 200E-6; CAL:VAL",
            ),
            pt(
                false,
                "DCI",
                "20 mA",
                20e-3,
                10e-3,
                0.0,
                false,
                "CONF:CURR:DC 20E-3; CAL:VAL",
            ),
            pt(
                false,
                "DCI",
                "2 A",
                2.0,
                1.0,
                0.0,
                false,
                "CONF:CURR:DC 2; CAL:VAL",
            ),
            pt(
                false,
                "DCI",
                "10 A",
                10.0,
                5.0,
                0.0,
                false,
                "CONF:CURR:DC 10; CAL:VAL",
            ),
            pt(
                false,
                "ACV",
                "2 V (1 kHz)",
                2.0,
                1.0,
                1000.0,
                false,
                "CONF:VOLT:AC 2; CAL:VAL",
            ),
            pt(
                false,
                "ACV",
                "20 V (1 kHz)",
                20.0,
                10.0,
                1000.0,
                false,
                "CONF:VOLT:AC 20; CAL:VAL",
            ),
            pt(
                false,
                "ACV",
                "200 V (1 kHz)",
                200.0,
                100.0,
                1000.0,
                false,
                "CONF:VOLT:AC 200; CAL:VAL",
            ),
            pt(
                false,
                "ACV",
                "750 V (1 kHz)",
                750.0,
                700.0,
                1000.0,
                true,
                "CONF:VOLT:AC 750; CAL:VAL",
            ),
        ],
        _ => Vec::new(),
    }
}

/// Parameters for Wavetek / Datron 4950 Multifunction Transfer Standard Certified Calibration,
/// 2-Wire Lead Characterization, Frequency Calibration, and persistent History Data Storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ArtifactDatron4950Config {
    /// Legacy field retained for `.local.json` backward compatibility (unused by `ENBCAL CERTIFIED`).
    pub passnumber: String,
    /// Legacy date stamp field retained for `.local.json` backward compatibility.
    pub cal_due_date_stamp: String,
    /// Operator characterization audit note stored in the history archive.
    pub operator_note: String,
    /// Optional ambient temperature (°C) recorded in the history entry.
    pub ambient_temp_c: f64,
    /// Optional ambient relative humidity (% RH) recorded in the history entry.
    pub ambient_rh_pct: f64,
    /// Record Certified Calibration nominal ambient temperature as 23 °C (`CERT_AMB DEG23C`) vs 20 °C (`CERT_AMB DEG20C`).
    pub cert_ambient_23c: bool,
    /// Synchronize the 4950 internal clock/calendar (`DATE "yyyy-mmm-dd hr:nn"`) upon entering Certified Calibration.
    pub sync_clock_date: bool,
    /// Annotate Certified Calibration date and internal sensor temperature on exit (`EXIT DATE` vs `EXIT`).
    pub annotate_exit_date: bool,
    /// Characterize nominated 2-wire Ohms input lead (`LEAD_NO` + `CHSE? LEAD`) while in Certified Calibration.
    pub characterize_2w_lead: bool,
    /// Serial number of the 2-wire Ohms input lead to register (`LEAD_NO "<sn>"`).
    pub lead_serial: String,
    /// Run 300 Hz (±10%) frequency calibration (`CAL_FREQ?`) while in Certified Calibration.
    pub run_freq_cal: bool,
    /// Target frequency in Hz (`270.0..=330.0`, nominal `300.0`) for `CAL_FREQ?`.
    pub freq_cal_hz: f64,
    /// Run Front-terminal 4-wire short zero (`DCV 0.1,PCENT_0,LCL_GUARD` -> `CAL?`).
    pub run_zero_front: bool,
    /// Run Rear-terminal 4-wire short zero characterization.
    pub run_zero_rear: bool,
    /// Per-range Certified Calibration points (DCV, ACV, OHM 4W, DCI, ACI) using OEM 4950 syntax.
    pub char_points: Vec<DmmManualRangePoint>,
    /// Apply Certified corrections (`CORRECTN CERTIFIED`) after exiting calibration mode.
    pub apply_certified_corrections_after: bool,
    /// Persist timestamped characterization & drift snapshot in `<output_dir>/datron4950_history/history.json`.
    pub store_history_record: bool,
}

impl Default for ArtifactDatron4950Config {
    fn default() -> Self {
        let pt = |en: bool, f: &str, lbl: &str, r: f64, v: f64, hz: f64, hv: bool, hint: &str| {
            DmmManualRangePoint {
                enabled: en,
                function: f.to_string(),
                range_label: lbl.to_string(),
                range_si: r,
                exact_ref: v,
                freq_hz: hz,
                requires_hv: hv,
                cal_cmd_hint: hint.to_string(),
            }
        };
        Self {
            passnumber: String::new(),
            cal_due_date_stamp: String::new(),
            operator_note: String::new(),
            ambient_temp_c: 23.0,
            ambient_rh_pct: 45.0,
            cert_ambient_23c: true,
            sync_clock_date: true,
            annotate_exit_date: true,
            characterize_2w_lead: false,
            lead_serial: "LEAD-001".to_string(),
            run_freq_cal: false,
            freq_cal_hz: 300.0,
            run_zero_front: true,
            run_zero_rear: false,
            char_points: vec![
                pt(
                    false,
                    "DCV",
                    "100 mV",
                    0.1,
                    0.1,
                    0.0,
                    false,
                    "DCV 0.1,PCENT_100,LCL_GUARD",
                ),
                pt(
                    false,
                    "DCV",
                    "1 V",
                    1.0,
                    1.0,
                    0.0,
                    false,
                    "DCV 1,PCENT_100,LCL_GUARD",
                ),
                pt(
                    true,
                    "DCV",
                    "10 V",
                    10.0,
                    10.0,
                    0.0,
                    false,
                    "DCV 10,PCENT_100,LCL_GUARD",
                ),
                pt(
                    false,
                    "DCV",
                    "100 V",
                    100.0,
                    100.0,
                    0.0,
                    false,
                    "DCV 100,PCENT_100,LCL_GUARD",
                ),
                pt(
                    false,
                    "DCV",
                    "1000 V (HV)",
                    1000.0,
                    1000.0,
                    0.0,
                    true,
                    "DCV 1000,PCENT_100,LCL_GUARD",
                ),
                pt(
                    false,
                    "ACV",
                    "100 mV (1 kHz)",
                    0.1,
                    0.1,
                    1000.0,
                    false,
                    "ACV 0.1,FREQ_1K,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "ACV",
                    "1 V (1 kHz)",
                    1.0,
                    1.0,
                    1000.0,
                    false,
                    "ACV 1,FREQ_1K,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "ACV",
                    "10 V (1 kHz)",
                    10.0,
                    10.0,
                    1000.0,
                    false,
                    "ACV 10,FREQ_1K,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "ACV",
                    "100 V (1 kHz)",
                    100.0,
                    100.0,
                    1000.0,
                    false,
                    "ACV 100,FREQ_1K,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "ACV",
                    "1000 V (1 kHz, HV)",
                    1000.0,
                    1000.0,
                    1000.0,
                    true,
                    "ACV 1000,FREQ_1K,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "OHM",
                    "10 Ω (4W)",
                    10.0,
                    10.0,
                    0.0,
                    false,
                    "OHMS 10,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "OHM",
                    "100 Ω (4W)",
                    100.0,
                    100.0,
                    0.0,
                    false,
                    "OHMS 100,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "OHM",
                    "1 kΩ (4W)",
                    1e3,
                    1e3,
                    0.0,
                    false,
                    "OHMS 1000,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    true,
                    "OHM",
                    "10 kΩ (4W)",
                    10e3,
                    10e3,
                    0.0,
                    false,
                    "OHMS 10000,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "OHM",
                    "100 kΩ (4W)",
                    100e3,
                    100e3,
                    0.0,
                    false,
                    "OHMS 100000,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "OHM",
                    "1 MΩ (4W)",
                    1e6,
                    1e6,
                    0.0,
                    false,
                    "OHMS 1E6,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "OHM",
                    "10 MΩ (4W)",
                    10e6,
                    10e6,
                    0.0,
                    false,
                    "OHMS 1E7,PCENT_100,FWR,LCL_GUARD",
                ),
                pt(
                    false,
                    "DCI",
                    "10 mA",
                    10e-3,
                    10e-3,
                    0.0,
                    false,
                    "DCI 0.01,PCENT_100,LCL_GUARD",
                ),
                pt(
                    false,
                    "DCI",
                    "1 A",
                    1.0,
                    1.0,
                    0.0,
                    false,
                    "DCI 1,PCENT_100,LCL_GUARD",
                ),
                pt(
                    false,
                    "ACI",
                    "10 mA (1 kHz)",
                    10e-3,
                    10e-3,
                    1000.0,
                    false,
                    "ACI 0.01,FREQ_1K,PCENT_100,LCL_GUARD",
                ),
                pt(
                    false,
                    "ACI",
                    "1 A (1 kHz)",
                    1.0,
                    1.0,
                    1000.0,
                    false,
                    "ACI 1,FREQ_1K,PCENT_100,LCL_GUARD",
                ),
            ],
            apply_certified_corrections_after: true,
            store_history_record: true,
        }
    }
}

/// Bench connection & calibration procedure configuration sent from the UI to the engine.
/// Generalized external adjustment parameters for supported Reference DMMs & Nanovoltmeters
/// beyond HP 3458A (`Artifact3458AConfig`), Datron 1271/1281 (`ArtifactDatron1281Config`),
/// and Wavetek / Datron 4950 (`ArtifactDatron4950Config`):
/// Fluke 8508A, Keithley 2002 / 2001 (+1801) / 2182A / 182, HP 34420A, and Siglent SDM3065X.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GenericDmmArtifactConfig {
    /// Instrument security code / passnumber (e.g. `HP034420`, `KI002182`, `SDM3065X`, or Fluke 8508A passnumber).
    pub security_code: String,
    /// Audit string / calibration note written via `CAL:STR` or `EXITCAL`.
    pub cal_string: String,
    /// Calibration due date stamp (`:CAL:PROT:NDUE` or `EXITCAL "<date>"`).
    pub cal_due_date: String,
    /// Execute Front / Channel 1 low-thermal short zero adjustment.
    pub run_zero_front: bool,
    /// Execute Rear / Channel 2 low-thermal short zero adjustment (where hardware supports Ch2/Rear).
    pub run_zero_rear: bool,
    /// Execute internal AC self-calibration (`:CAL:PROT:AC` on Keithley 2001/2002) or Selfcal (`*CAL?` on Fluke 8508A).
    pub run_self_cal: bool,
    /// Execute certified DC Voltage gain point (legacy single-point fallback when `per_range_points` is empty).
    pub run_dcv_gain: bool,
    pub exact_dcv_ref: f64,
    /// Execute certified 4-Wire Resistance gain point (legacy single-point fallback).
    pub run_ohm_gain: bool,
    pub exact_ohm_ref: f64,
    /// Execute certified DC Current gain point (legacy single-point fallback).
    pub run_dci_gain: bool,
    pub exact_dci_ref: f64,
    /// Execute certified AC Voltage gain point (legacy single-point fallback).
    pub run_acv_gain: bool,
    pub exact_acv_ref: f64,
    pub acv_freq_hz: f64,
    /// Enable Keithley 1801 Nanovolt Preamp ranges (20 µV..200 mV) when adjusting Keithley 2001.
    pub keithley_1801_preamp_enabled: bool,
    /// Active DMM model that populated `per_range_points` (re-seeded when active DMM changes).
    pub per_range_dmm_owner: Option<PrimaryReferenceDmm>,
    /// Per-range manual adjustment matrix for the active Reference DMM.
    pub per_range_points: Vec<DmmManualRangePoint>,
    /// Commit constants to non-volatile memory and re-lock calibration security upon completion.
    pub store_and_lock: bool,
}

impl GenericDmmArtifactConfig {
    /// Ensures `per_range_points` is populated for `dmm` (and updated when switching DMMs).
    pub fn ensure_ranges_for(&mut self, dmm: PrimaryReferenceDmm) {
        if self.per_range_dmm_owner != Some(dmm) || self.per_range_points.is_empty() {
            self.per_range_points =
                default_manual_range_points_for(dmm, self.keithley_1801_preamp_enabled);
            self.per_range_dmm_owner = Some(dmm);
        }
    }
}

impl Default for GenericDmmArtifactConfig {
    fn default() -> Self {
        Self {
            security_code: String::new(),
            cal_string: String::new(),
            cal_due_date: String::new(),
            run_zero_front: true,
            run_zero_rear: false,
            run_self_cal: true,
            run_dcv_gain: true,
            exact_dcv_ref: 10.0,
            run_ohm_gain: true,
            exact_ohm_ref: 10_000.0,
            run_dci_gain: false,
            exact_dci_ref: 0.01,
            run_acv_gain: false,
            exact_acv_ref: 10.0,
            acv_freq_hz: 1_000.0,
            keithley_1801_preamp_enabled: false,
            per_range_dmm_owner: None,
            per_range_points: Vec::new(),
            store_and_lock: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfiguration {
    pub calibrator_endpoint: EndpointConfig,
    pub meter_endpoint: EndpointConfig,
    #[serde(default)]
    pub user_tags: InstrumentUserTags,
    #[serde(default)]
    pub keep_display_name: InstrumentKeepDisplayFlags,
    #[serde(default)]
    pub operation_mode: OperationMode,
    /// Transfer methodology used when `operation_mode == OperationMode::DisciplinedCalibration`
    /// (`Aba`, `Ab`, or `SynchronousParallel`).
    #[serde(default)]
    pub disciplined_transfer_mode: crate::DisciplinedTransferMode,
    /// Role assignment (`A` vs `B`) between Reference DMM and DUT DMM in Disciplined Calibration.
    #[serde(default)]
    pub disciplined_role_assignment: crate::DisciplinedRoleAssignment,
    /// Under-test (DUT) multimeter model when `operation_mode == OperationMode::DisciplinedCalibration`.
    #[serde(default)]
    pub disciplined_dut_dmm: PrimaryReferenceDmm,
    /// Optional separate transport endpoint for the DUT multimeter in Disciplined Calibration
    /// (required for `SynchronousParallel`; in `Aba`/`Ab` mode, falls back to `meter_endpoint` if unset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disciplined_dut_endpoint: Option<EndpointConfig>,
    /// Whether the separate Disciplined Calibration DUT/reference DMM endpoint is enabled.
    #[serde(default = "default_true")]
    pub disciplined_dut_enabled: bool,
    /// When `false` (default), Instrument A is treated as Standard and Instrument B as DUT.
    /// When `true`, roles are reversed (Instrument A = DUT, Instrument B = Standard) and TUR
    /// evaluation matches the reversed definition.
    #[serde(default)]
    pub swap_standard_dut_roles: bool,
    #[serde(default = "default_io_timeout_secs")]
    pub io_timeout_secs: u64,
    #[serde(default)]
    pub io_timeout_ms: Option<u32>,
    pub serial_override: Option<String>,
    pub ambient_temp_c: f64,
    pub nplc: f64,
    /// HP 3458A ACV/ACI aperture integration time in seconds (`5e-7 ..= 1.0` s, default `0.01` s).
    #[serde(default = "default_ac_aperture_secs")]
    pub ac_aperture_secs: f64,
    pub readings_per_point: usize,
    /// Number of initial readings rejected at each test point to discard thermal/dielectric soak transients.
    #[serde(default)]
    pub discard_first_readings: usize,
    /// Real-time "Samples to settle" auto-stop algorithm configuration.
    #[serde(default)]
    pub samples_to_settle: crate::settling::SamplesToSettleConfig,
    /// When `false`, Range Adjustment runs in As-Found (Read-Only) mode without storing constants.
    pub perform_adjustment: bool,
    /// Explicit operator authorization to source > 100 V (`220 V`, `750 V`, `1000 V` points).
    pub allow_hv_above_100v: bool,
    /// True calibrated values of the external artifacts used in 57xx Artifact Adjustment (`732B`, `742A-10k`, `742A-1`).
    pub artifact_10v_pos: f64,
    pub artifact_10v_neg: f64,
    pub artifact_10k_ohm: f64,
    pub artifact_1_ohm: f64,
    #[serde(default)]
    pub extended_standards: ExtendedStandardsConfig,
    #[serde(default)]
    pub artifact_3458a: Artifact3458AConfig,
    #[serde(default)]
    pub artifact_datron1281: ArtifactDatron1281Config,
    #[serde(default)]
    pub artifact_datron4950: ArtifactDatron4950Config,
    #[serde(default)]
    pub artifact_dmm: GenericDmmArtifactConfig,
    /// Functions enabled for Range Adjustment and Performance Verification:
    /// e.g. `["DCV", "ACV", "OHM", "DCI", "ACI"]`.
    pub enabled_functions: Vec<String>,
    /// Optional external shunt resistance (Ohms, e.g. `0.1`) for current points > 1.05 A.
    pub external_shunt_ohms: Option<f64>,
    /// Physical lead/harness mode (`individual_leads`, `pentahose5_wire`, `hexahose6_wire_guard`).
    #[serde(default)]
    pub cable_harness: CableHarnessMode,
    /// Calibrator (UUT) specification interval for tolerance limit lookups.
    #[serde(default = "default_cal_spec_interval")]
    pub cal_spec_interval: CalInterval,
    /// Reference DMM / standard specification interval for uncertainty & TUR calculations.
    pub ref_spec_interval: CalInterval,
    pub meter_has_opt002: bool,
    /// 3458A A9 reference stability tier (`Standard` 8 ppm/yr, `Opt002` 4 ppm/yr, or `Hfl` 2 ppm/yr).
    #[serde(default)]
    pub meter_ref_tier: Meter3458ARefTier,
    /// 3458A offset-compensated ohms (`OCOMP`) mode and settling `DELAY` (seconds).
    #[serde(default)]
    pub meter_ocomp_mode: MeterOcompMode,
    #[serde(default = "default_ocomp_delay_secs")]
    pub meter_ocomp_delay_secs: f64,
    /// When enabled, blanks the HP 3458A front-panel VFD (`DISP OFF,' '`) during active runs
    /// and restores `DISP ON` on Stop, Abort, Disconnect, and Release-to-Local.
    #[serde(default)]
    pub meter_3458a_blank_display: bool,
    /// Output directory for backups, `.jsonl` journals, debug `.log` files, CSV exports, and PDF reports.
    pub output_dir: PathBuf,
    /// When running against `EndpointConfig::Simulated`, shortens multi-second settling delays
    /// and auto-confirms operator connection gates when `auto_confirm_gates_in_sim` is set.
    pub sim_fast_settle: bool,
    pub auto_confirm_gates_in_sim: bool,
    #[serde(default)]
    pub calibrator_family: CalibratorFamily,
    /// When using a Fluke 5440A/B calibrator, route DCV points `<= ±2.2 V` through the
    /// precision internal voltage divider (`DIVY` on the front-panel `DIVIDED OUTPUT` posts),
    /// pausing at an operator wiring gate whenever switching between `DIVIDED OUTPUT` and `OUTPUT`.
    #[serde(default)]
    pub fluke_5440_divider_mode: bool,
    /// When `fluke_5440_divider_mode` is enabled on a Fluke 5440A/B, controls which wiring gate
    /// runs first: `false` (default) runs DIVIDED OUTPUT (`<= 2.2 V`) first; `true` runs normal
    /// OUTPUT (`> 2.2 V`) first to avoid swapping leads when already wired to normal OUTPUT.
    #[serde(default)]
    pub fluke_5440_normal_output_first: bool,
    /// Optional thermal-EMF settling wait (seconds) immediately after the operator confirms a
    /// wiring-change gate so cable-handling thermal voltages decay before measurement begins.
    #[serde(default)]
    pub post_gate_thermal_settle_secs: f64,
    #[serde(default)]
    pub current_post: CurrentPostChoice,
    #[serde(default)]
    pub ext_guard_enabled: bool,
    #[serde(default)]
    pub custom_ref_uncert_ppm: Option<f64>,
    #[serde(default)]
    pub point_profile: VerificationPointProfile,
    #[serde(default)]
    pub custom_points: Vec<EditableTestPoint>,
    #[serde(default)]
    pub pre_run_calibrator_cmds: String,
    #[serde(default)]
    pub pre_run_meter_cmds: String,
    #[serde(default)]
    pub env_sensor: EnvSensorConfig,
    #[serde(default)]
    pub lab_config: pandora_environmentals::LabConfiguration,
    #[serde(default)]
    pub latest_weather: Option<pandora_environmentals::WeatherReading>,
    #[serde(default)]
    pub lab_env_summary: Option<LabEnvSummary>,
    /// Session-only diagnostics mode: always OFF by default on launch (`#[serde(skip)]`) and
    /// active globally across all operations (Verification, AC Flatness, Linearity, Diagnostics)
    /// until the application is closed.
    #[serde(skip)]
    pub dont_stop_on_faults: bool,
    #[serde(default)]
    pub adjustments_unlocked: bool,
    /// Universal opt-in Dry-Run mode for Instrument Adjustments.
    ///
    /// When `true`, any adjustment campaign or standalone adjustment action (including
    /// OEM-validated instruments) runs strictly as a zero-hardware-I/O Dry-Run Preview
    /// without opening physical transport sessions, transmitting bus commands, or
    /// writing NVM/EEPROM/CalRAM, and without requiring the live adjustment unlock password.
    #[serde(default)]
    pub adjustment_dry_run: bool,
    #[serde(default)]
    pub meter_5790a_endpoint: Option<EndpointConfig>,
    #[serde(default)]
    pub use_5790a_for_acv: bool,
    #[serde(default)]
    pub use_5790a_for_aci: bool,
    /// For Alternate 5790A ACV/ACI modes: suppress dropping the calibrator to `STBY` between
    /// points/frequencies; hold a `1 mV` low-potential keep-alive output during reconfigurations.
    #[serde(default)]
    pub keep_source_alive_5790a: bool,
    #[serde(default)]
    pub a40b_shunt_resistance_override_ohms: Option<f64>,
    #[serde(default)]
    pub meter_5790a_input: Meter5790AInputChoice,
    #[serde(default)]
    pub meter_5790a_ext_guard: bool,
    #[serde(default = "default_true")]
    pub meter_5790a_hires: bool,
    #[serde(default)]
    pub meter_5790a_dfilt_mode: Meter5790ADfiltMode,
    #[serde(default)]
    pub meter_5790a_dfilt_restart: Meter5790ADfiltRestart,
    #[serde(default)]
    pub pre_run_5790a_cmds: String,
    /// Configured `CAL_SECURE` passcode on a physical Fluke 5730A (redacted on bundle export).
    #[serde(default)]
    pub cal_secure_5730a_passcode: String,
    /// Installed hardware options verified on the physical Datron 4708 / 4808 chassis.
    #[serde(default = "default_true")]
    pub datron_opt_20_acv: bool,
    #[serde(default = "default_true")]
    pub datron_opt_30_hv_1000v: bool,
    #[serde(default = "default_true")]
    pub datron_opt_40_current: bool,
    #[serde(default = "default_true")]
    pub datron_opt_50_resistance: bool,
    #[serde(default)]
    pub datron_opt_60_current_10a: bool,
    #[serde(default)]
    pub datron_opt_70_wideband: bool,
    /// Active verification data-capture stage (`As-Found` vs `As-Returned` post-adjustment merge).
    #[serde(default)]
    pub capture_stage: CaptureStageMode,
    /// Selected Fluke 5790 AC Measurement Standard model (`5790A` or `5790B`).
    #[serde(default)]
    pub fluke_5790_model: pandora_instruments::Fluke5790Model,
    /// Optional global soak delay override (seconds) applied before sampling each test point unless overridden per-row.
    #[serde(default)]
    pub global_soak_delay_secs: Option<f64>,
    /// Operator uncertainty budget overrides, confidence level, and additional contributors (shunts, dividers, custom).
    #[serde(default)]
    pub uncertainty_budget: crate::uncertainty_budget::UncertaintyBudgetConfig,
    /// Primary reference DMM family attached to `meter_endpoint` (`HP 3458A` or `Datron 1281`).
    #[serde(default)]
    pub primary_dmm: PrimaryReferenceDmm,
    /// Datron 1271 front / rear input terminal selection (`INPUT FRONT/REAR/OFF`).
    #[serde(default)]
    pub datron1271_input_terminal: pandora_instruments::Datron1271InputTerminal,
    /// Datron 1271 High-Resolution ACV mode (`RESL6`, `FAST_OFF`).
    #[serde(default = "default_true")]
    pub datron1271_acv_hires: bool,
    /// Datron 1271 AC coupling (`ACCP` vs `DCCP`).
    #[serde(default)]
    pub datron1271_acv_coupling: pandora_instruments::Datron1271Coupling,
    /// Datron 1271 AC analog bandwidth filter (`Auto`, `FILT100`, `FILT40`, `FILT10`, `FILT1`).
    #[serde(default)]
    pub datron1271_acv_filter: pandora_instruments::Datron1271AcFilterBand,
    /// Datron 1271 measurement resolution (`RESL4`..`RESL8`).
    #[serde(default)]
    pub datron1271_resolution: pandora_instruments::Datron1271Resolution,
    /// Datron 1271 True-Ohms (thermal-EMF offset-compensated resistance) on `10 Ω..10 kΩ`.
    #[serde(default = "default_true")]
    pub datron1271_true_ohms: bool,
    /// Datron 1271 guard connection mode (`INT_GRD` / `EXT_GRD`).
    #[serde(default)]
    pub datron1271_guard_mode: pandora_instruments::Datron1271GuardMode,
    /// Datron 1271 internal Selfcal correction (`SELFCORR ON/OFF`).
    #[serde(default = "default_true")]
    pub datron1271_selfcorr: bool,
    /// Datron / Wavetek 4950 front / rear input terminal selection (`INPUT FRONT/REAR/OFF`).
    #[serde(default)]
    pub datron4950_input_terminal: pandora_instruments::Datron4950InputTerminal,
    /// Datron 4950 High-Resolution ACV mode (`RESL6`, `FAST_OFF`).
    #[serde(default = "default_true")]
    pub datron4950_acv_hires: bool,
    /// Datron 4950 AC coupling (`ACCP` vs `DCCP`).
    #[serde(default)]
    pub datron4950_acv_coupling: pandora_instruments::Datron4950Coupling,
    /// Datron 4950 AC analog bandwidth filter (`Auto`, `FILT100`, `FILT40`, `FILT10`, `FILT1`).
    #[serde(default)]
    pub datron4950_acv_filter: pandora_instruments::Datron4950AcFilterBand,
    /// Datron 4950 measurement resolution (`RESL4`..`RESL8`).
    #[serde(default)]
    pub datron4950_resolution: pandora_instruments::Datron4950Resolution,
    /// Datron 4950 True-Ohms (thermal EMF offset-compensated resistance) on `1 Ω..10 kΩ`.
    #[serde(default = "default_true")]
    pub datron4950_true_ohms: bool,
    /// Datron 4950 companion Model 4953 external 10 A current shunt enabled.
    #[serde(default)]
    pub datron4950_shunt_4953: bool,
    /// Datron 4950 guard connection mode (`INT_GRD` / `EXT_GRD`).
    #[serde(default)]
    pub datron4950_guard_mode: pandora_instruments::Datron4950GuardMode,
    /// Datron 4950 internal Selfcal correction (`SELFCORR ON/OFF`).
    #[serde(default = "default_true")]
    pub datron4950_selfcorr: bool,
    /// Fluke 8508A front / rear / ratio input terminal selection (`INPUT FRONT/REAR/RATIO/OFF`).
    #[serde(default)]
    pub fluke8508a_input_terminal: pandora_instruments::Fluke8508aInputTerminal,
    /// Fluke 8508A High-Resolution ACV mode (`RESL6`, `FAST_OFF`).
    #[serde(default = "default_true")]
    pub fluke8508a_acv_hires: bool,
    /// Fluke 8508A AC coupling (`ACCP` vs `DCCP`).
    #[serde(default)]
    pub fluke8508a_acv_coupling: pandora_instruments::Fluke8508aCoupling,
    /// Fluke 8508A AC analog bandwidth filter (`Auto`, `FILT100`, `FILT40`, `FILT10`, `FILT1`).
    #[serde(default)]
    pub fluke8508a_acv_filter: pandora_instruments::Fluke8508aAcFilterBand,
    /// Fluke 8508A measurement resolution (`RESL5`..`RESL8`).
    #[serde(default)]
    pub fluke8508a_resolution: pandora_instruments::Fluke8508aResolution,
    /// Fluke 8508A True-Ohms (switched current-reversal offset-compensated resistance) on `2 Ω..20 kΩ`.
    #[serde(default = "default_true")]
    pub fluke8508a_true_ohms: bool,
    /// Fluke 8508A guard connection mode (`INT_GRD` / `EXT_GRD`).
    #[serde(default)]
    pub fluke8508a_guard_mode: pandora_instruments::Fluke8508aGuardMode,
    /// Datron 1281 front / rear input terminal & dual-channel ratio selection (`INPUT FRONT/CH_A/CH_B/DIV_B/SUB_B/DEVTN/OFF`).
    #[serde(default)]
    pub datron1281_input_terminal: pandora_instruments::Datron1281InputTerminal,
    /// Datron 1281 High-Resolution ACV mode (`RESL6`, `FAST_OFF`).
    #[serde(default = "default_true")]
    pub datron1281_acv_hires: bool,
    /// Datron 1281 AC coupling (`ACCP` vs `DCCP`).
    #[serde(default)]
    pub datron1281_acv_coupling: pandora_instruments::Datron1281Coupling,
    /// Datron 1281 AC analog bandwidth filter (`Auto`, `FILT100`, `FILT40`, `FILT10`, `FILT1`).
    #[serde(default)]
    pub datron1281_acv_filter: pandora_instruments::Datron1281AcFilterBand,
    /// Datron 1281 measurement resolution (`RESL4`..`RESL8`).
    #[serde(default)]
    pub datron1281_resolution: pandora_instruments::Datron1281Resolution,
    /// Datron 1281 True-Ohms (thermal-EMF offset-compensated resistance) on `10 Ω..10 kΩ`.
    #[serde(default = "default_true")]
    pub datron1281_true_ohms: bool,
    /// Datron 1281 guard connection mode (`INT_GRD` / `EXT_GRD`).
    #[serde(default)]
    pub datron1281_guard_mode: pandora_instruments::Datron1281GuardMode,
    /// Datron 1281 internal Selfcal correction (`SELFCORR ON/OFF`).
    #[serde(default = "default_true")]
    pub datron1281_selfcorr: bool,
    /// Datron 1281 analog DC / Ohms input filter (`FILT_ON` / `FILT_OFF`).
    /// Defaults to `false` (`FILT_OFF`) to avoid ~36–55 s/sample `TRUE_OHMS` integrations.
    #[serde(default)]
    pub datron1281_dc_filter: bool,
    /// Keithley 2001 integration period in Power Line Cycles (`0.01..=10.0`).
    #[serde(default = "default_k2001_nplc")]
    pub keithley2001_nplc: f64,
    /// Keithley 2001 offset-compensated ohms (`RES`/`FRES` up to `20 kΩ`).
    #[serde(default)]
    pub keithley2001_ocomp: bool,
    /// Keithley 1801 Nanovolt Preamp enable (requires Keithley 2001 B-series firmware).
    #[serde(default)]
    pub keithley2001_preamp_1801: bool,
    /// Keithley 1801 Nanovolt Preamp filter speed (`Slow`, `Medium`, `Fast`).
    #[serde(default)]
    pub keithley2001_preamp_filter: pandora_instruments::Keithley1801FilterSpeed,
    /// Keithley 2002 integration period in Power Line Cycles (`0.01..=50.0`).
    #[serde(default = "default_k2001_nplc")]
    pub keithley2002_nplc: f64,
    /// Keithley 2002 offset-compensated ohms (`RES`/`FRES` up to `200 kΩ`).
    #[serde(default)]
    pub keithley2002_ocomp: bool,
    /// Keithley 2002 autozero mode (`Normal` vs `Synchronous`).
    #[serde(default)]
    pub keithley2002_autozero_type: pandora_instruments::Keithley2002AutozeroType,
    /// Keithley 2002 line synchronization (`:SYST:LSYN:STAT ON|OFF`).
    #[serde(default = "default_true")]
    pub keithley2002_line_sync: bool,
    /// HP / Agilent 34420A active channel / function (CH1/CH2 DCV, Ratio, Diff, 2W/4W/Low-Power/Dry-Circuit Ohms).
    #[serde(default)]
    pub hp34420a_function: pandora_instruments::Hp34420aFunction,
    /// HP / Agilent 34420A integration period in PLC (`0.02..=200`).
    #[serde(default = "default_k2001_nplc")]
    pub hp34420a_nplc: f64,
    /// HP / Agilent 34420A input filter enable (`INP:FILT:STAT`).
    #[serde(default = "default_true")]
    pub hp34420a_filter_enabled: bool,
    /// HP / Agilent 34420A input filter type (`Analog`, `Digital`, `Both`).
    #[serde(default)]
    pub hp34420a_filter_type: pandora_instruments::Hp34420aFilterType,
    /// HP / Agilent 34420A zero-point nulling (`CALC:FUNC NULL`).
    #[serde(default)]
    pub hp34420a_zero_null_enabled: bool,
    /// HP / Agilent 34420A thermal EMF polarity reversal (`(+V - (-V)) / 2`).
    #[serde(default = "default_true")]
    pub hp34420a_polarity_reversal: bool,
    /// Keithley 182 resolution (`Digits5_5` / `Digits6_5`).
    #[serde(default)]
    pub keithley182_resolution: pandora_instruments::Keithley182Resolution,
    /// Keithley 182 integration rate (`S0`=3ms, `S1`=1 PLC, `S2`=100ms).
    #[serde(default)]
    pub keithley182_integration_rate: pandora_instruments::Keithley182IntegrationRate,
    /// Keithley 182 analog low-pass filter (`O0`/`O1`).
    #[serde(default)]
    pub keithley182_analog_filter: bool,
    /// Keithley 182 digital filter response (`P0`..`P3`).
    #[serde(default)]
    pub keithley182_digital_filter: pandora_instruments::Keithley182DigitalFilter,
    /// Keithley 182 zero-point relative nulling (`Z0`/`Z1`).
    #[serde(default)]
    pub keithley182_rel_enabled: bool,
    /// Keithley 182 thermal EMF polarity reversal (`(+V - (-V)) / 2`).
    #[serde(default = "default_true")]
    pub keithley182_polarity_reversal: bool,
    /// Keithley 2182 / 2182A active input channel (`CH1` or `CH2`).
    #[serde(default)]
    pub keithley2182_channel: pandora_instruments::Keithley2182Channel,
    /// Keithley 2182 / 2182A analog low-pass filter (`:SENS:VOLT:CHAN<n>:LPAS`).
    #[serde(default)]
    pub keithley2182_analog_filter: bool,
    /// Keithley 2182 / 2182A digital filter enabled (`:SENS:VOLT:CHAN<n>:DFIL:STAT`).
    #[serde(default = "default_true")]
    pub keithley2182_digital_filter: bool,
    /// Keithley 2182 / 2182A zero-point REL nulling (`:SENS:VOLT:CHAN<n>:REF:STAT`).
    #[serde(default)]
    pub keithley2182_rel_enabled: bool,
    /// Keithley 2182 / 2182A thermal EMF polarity reversal (`(+V - (-V)) / 2`).
    #[serde(default = "default_true")]
    pub keithley2182_polarity_reversal: bool,
    /// Siglent SDM3065X integration period in Power Line Cycles (`0.005|0.05|0.5|1|10|100`).
    #[serde(default = "default_k2001_nplc")]
    pub siglent_sdm3065x_nplc: f64,
    /// Siglent SDM3065X auto-zero (`ZERO:AUTO ON|OFF`).
    #[serde(default = "default_true")]
    pub siglent_sdm3065x_autozero: bool,
    /// Siglent SDM3065X >10 GΩ input impedance on 200 mV and 2 V DCV ranges.
    #[serde(default)]
    pub siglent_sdm3065x_high_z_10g: bool,
    /// External Precision Low-Voltage Divider profile (Keithley Model 262 or Custom/DIY, < 100 mV Extended Calibration Mode).
    #[serde(default)]
    pub precision_divider: crate::divider::PrecisionDividerProfile,
    /// Optional Measurements International Model 6010B DCC Resistance Bridge endpoint.
    #[serde(default)]
    pub mil6010b_endpoint: Option<EndpointConfig>,
    /// MIL 6010B DCC Resistance Bridge measurement setup (`Ix`, `T`, `Rs`, `Rx`, `M`, `J`).
    #[serde(default)]
    pub mil6010b_config: pandora_instruments::Mil6010bConfig,
    /// Optional programmable secondary resistance source driving the MIL 6010B `Rs` reference input
    /// in dual-source DCC setups (e.g., Fluke 5720A as `Rs` + Fluke 5450A as `Rx`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mil6010b_rs_source: Option<Mil6010bRsSourceConfig>,
    /// Option A UI toggle: also expose MIL 6010B as a Resistance Reference in the Main Sequencer
    /// alongside the dedicated DCC Bridge tab.
    #[serde(default)]
    pub mil6010b_in_main_sequencer: bool,
    /// When `mil6010b_in_main_sequencer` is enabled, route resistance verification through MIL 6010B.
    #[serde(default)]
    pub use_mil6010b_for_ohms: bool,
    /// Pre-run HP 3458A ACAL mode executed before starting main calibration points.
    #[serde(default)]
    pub pre_run_acal_3458a: PreRunAcal3458A,
    /// When `true`, PDF certificates format deviation/spec/uncertainty columns in absolute SI units
    /// matching the user's Results table toggle (`false` = relative ppm).
    #[serde(default)]
    pub report_show_abs_units: bool,
    /// Optional 0.8.x active multi-instrument bench setup (1..8+ footprints).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench_setup: Option<pandora_instruments::ial::BenchSetup>,
    /// Optional 0.8.x persistent footprint inventory referenced by `bench_setup`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint_inventory: Option<pandora_instruments::ial::FootprintInventory>,
    /// Optional 0.8.x active post-capture evaluation profile (per-footprint spec selections & overrides).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation_profile: Option<crate::live_eval::EvaluationProfile>,
}

impl RunConfiguration {
    /// Returns `true` if at least one primary reference DMM/voltmeter is enabled in the active
    /// IAL bench setup (or by default when no explicit IAL `bench_setup` is attached).
    pub fn has_reference_dmm(&self) -> bool {
        if let (Some(setup), Some(inv)) = (&self.bench_setup, &self.footprint_inventory) {
            let reg = pandora_instruments::ial::DriverRegistry::with_builtin_drivers();
            return setup.has_active_reference_dmm(inv, &reg);
        }
        true
    }

    /// Returns `true` if an AC transfer / wideband measurement standard (e.g. Fluke 5790A/B) is
    /// enabled in the active IAL bench setup (or configured via `meter_5790a_endpoint` when no
    /// explicit AC transfer instance is present in `bench_setup`).
    pub fn has_ac_transfer_standard(&self) -> bool {
        use pandora_instruments::ial::{
            DriverFunction, DriverRegistry, InstrumentDriver, InstrumentFamily,
        };
        if let (Some(setup), Some(inv)) = (&self.bench_setup, &self.footprint_inventory) {
            let reg = DriverRegistry::with_builtin_drivers();
            let has_slot = setup.instances.iter().any(|i| {
                inv.get(&i.footprint_id).is_some_and(|fp| {
                    !matches!(
                        fp.family,
                        InstrumentFamily::Calibrator
                            | InstrumentFamily::Source
                            | InstrumentFamily::Interconnect
                            | InstrumentFamily::Interface
                    ) && reg.get(&fp.driver_id).is_some_and(|d| {
                        d.metadata()
                            .supported_functions
                            .contains(&DriverFunction::WidebandAc)
                    })
                })
            });
            if has_slot {
                return setup.has_active_ac_transfer_standard(inv, &reg);
            }
        }
        self.meter_5790a_endpoint.is_some()
    }

    /// Returns `true` if a DCC resistance bridge (capability `DriverFunction::BridgeResistance`)
    /// is enabled in the active IAL bench setup (or configured via `mil6010b_endpoint` when no
    /// explicit DCC bridge instance is present in `bench_setup`).
    pub fn has_dcc_bridge(&self) -> bool {
        use pandora_instruments::ial::{DriverFunction, DriverRegistry, InstrumentDriver};
        if let (Some(setup), Some(inv)) = (&self.bench_setup, &self.footprint_inventory) {
            let reg = DriverRegistry::with_builtin_drivers();
            let has_slot = setup.instances.iter().any(|i| {
                inv.get(&i.footprint_id).is_some_and(|fp| {
                    reg.get(&fp.driver_id).is_some_and(|d| {
                        d.metadata()
                            .supported_functions
                            .contains(&DriverFunction::BridgeResistance)
                    })
                })
            });
            if has_slot {
                return setup.has_active_dcc_bridge(inv, &reg);
            }
        }
        self.mil6010b_endpoint.is_some()
    }

    /// Returns the canonical IAL `driver_id` for `self.primary_dmm`.
    pub fn primary_dmm_driver_id(&self) -> &'static str {
        match self.primary_dmm {
            PrimaryReferenceDmm::Hp3458A => "hp_3458a",
            PrimaryReferenceDmm::Datron1271 => "datron_1271",
            PrimaryReferenceDmm::Datron1281 => "datron_1281",
            PrimaryReferenceDmm::Datron4950 => "datron_4950",
            PrimaryReferenceDmm::Fluke8508a => "fluke_8508a",
            PrimaryReferenceDmm::Keithley2001 => "keithley_2001",
            PrimaryReferenceDmm::Keithley2002 => "keithley_2002",
            PrimaryReferenceDmm::Hp34420a => "hp_34420a",
            PrimaryReferenceDmm::Keithley182 => "keithley_182",
            PrimaryReferenceDmm::Keithley2182 => "keithley_2182a",
            PrimaryReferenceDmm::SiglentSdm3065x => "siglent_sdm3065x",
        }
    }

    fn footprint_from_meta(
        fp_id: pandora_instruments::ial::FootprintId,
        meta: &pandora_instruments::ial::InstrumentDriverMeta,
    ) -> pandora_instruments::ial::InstrumentFootprint {
        pandora_instruments::ial::InstrumentFootprint {
            footprint_id: fp_id,
            display_tag: meta.model.clone(),
            manufacturer: meta.manufacturer.clone(),
            model: meta.model.clone(),
            serial_number: String::new(),
            family: meta.family,
            driver_id: meta.driver_id.clone(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: None,
        }
    }

    /// Materializes `bench_setup` and `footprint_inventory` from the current endpoint configuration
    /// when not yet present so pure-IAL capability routing and mutations always operate on a
    /// single source of truth.
    pub fn ensure_ial_bench(&mut self) {
        use pandora_instruments::ial::{
            BenchSetup, DriverRegistry, FootprintId, InstrumentDriver, InstrumentInstance,
            InstrumentType,
        };
        if self.bench_setup.is_some() && self.footprint_inventory.is_some() {
            return;
        }
        let reg = DriverRegistry::with_builtin_drivers();
        let mut inv = self.footprint_inventory.take().unwrap_or_default();
        let mut setup = self.bench_setup.take().unwrap_or_else(|| BenchSetup {
            name: "Active Bench".to_string(),
            description: String::new(),
            instances: Vec::new(),
        });

        let mut add_slot = |fp_code: &str,
                            driver_id: &str,
                            role: InstrumentType,
                            enabled: bool,
                            ep: Option<&EndpointConfig>| {
            let Ok(fp_id) = FootprintId::new(fp_code) else {
                return;
            };
            if inv.get(&fp_id).is_none() {
                if let Some(drv) = reg.get(driver_id) {
                    inv.upsert(Self::footprint_from_meta(fp_id.clone(), drv.metadata()));
                }
            }
            if !setup.instances.iter().any(|i| i.footprint_id == fp_id) {
                setup.instances.push(InstrumentInstance {
                    footprint_id: fp_id,
                    instrument_type: role,
                    enabled,
                    selected_spec_interval: None,
                    pre_commands: None,
                    endpoint_override: ep.map(|e| e.bus_summary()),
                });
            }
        };

        let cal_drv = crate::bench_coordinator::calibrator_family_driver_id(self.calibrator_family);
        add_slot(
            "FP_CAL_PRIMARY",
            cal_drv,
            InstrumentType::Dut,
            true,
            Some(&self.calibrator_endpoint),
        );
        let dmm_drv = self.primary_dmm_driver_id();
        add_slot(
            "FP_DMM_PRIMARY",
            dmm_drv,
            InstrumentType::MeasurementReference,
            true,
            Some(&self.meter_endpoint),
        );
        if let Some(ref ep5790) = self.meter_5790a_endpoint {
            add_slot(
                "FP_AC_TRANSFER_PRIMARY",
                "fluke_5790a",
                InstrumentType::MeasurementReference,
                true,
                Some(ep5790),
            );
        }
        if let Some(ref ep6010) = self.mil6010b_endpoint {
            add_slot(
                "FP_DCC_BRIDGE_PRIMARY",
                "mil_6010b",
                InstrumentType::MeasurementReference,
                true,
                Some(ep6010),
            );
        }

        self.bench_setup = Some(setup);
        self.footprint_inventory = Some(inv);
    }

    /// Enables or disables primary reference DMM capability in the active IAL bench setup.
    pub fn set_reference_dmm_enabled(&mut self, enabled: bool) {
        use pandora_instruments::ial::{
            DriverFunction, DriverRegistry, FootprintId, InstrumentDriver, InstrumentFamily,
            InstrumentInstance, InstrumentType,
        };
        self.ensure_ial_bench();
        let reg = DriverRegistry::with_builtin_drivers();
        let dmm_drv = self.primary_dmm_driver_id().to_string();
        let meter_ep_summary = self.meter_endpoint.bus_summary();
        if let (Some(setup), Some(inv)) = (&mut self.bench_setup, &mut self.footprint_inventory) {
            let mut matched = false;
            for inst in &mut setup.instances {
                let Some(fp) = inv.get(&inst.footprint_id) else {
                    continue;
                };
                if !matches!(
                    fp.family,
                    InstrumentFamily::Multimeter | InstrumentFamily::Voltmeter
                ) {
                    continue;
                }
                let is_special = reg.get(&fp.driver_id).is_some_and(|drv| {
                    let f = &drv.metadata().supported_functions;
                    f.contains(&DriverFunction::WidebandAc)
                        || f.contains(&DriverFunction::BridgeResistance)
                });
                if !is_special {
                    inst.enabled = enabled;
                    matched = true;
                }
            }
            if enabled && !matched {
                if let (Ok(fp_id), Some(drv)) =
                    (FootprintId::new("FP_DMM_PRIMARY"), reg.get(&dmm_drv))
                {
                    inv.upsert(Self::footprint_from_meta(fp_id.clone(), drv.metadata()));
                    setup.instances.push(InstrumentInstance {
                        footprint_id: fp_id,
                        instrument_type: InstrumentType::MeasurementReference,
                        enabled: true,
                        selected_spec_interval: None,
                        pre_commands: None,
                        endpoint_override: Some(meter_ep_summary),
                    });
                }
            }
        }
    }

    /// Enables or disables AC transfer standard capability in the active IAL bench setup and
    /// synchronizes `meter_5790a_endpoint`.
    pub fn set_ac_transfer_standard_enabled(
        &mut self,
        enabled: bool,
        endpoint: Option<EndpointConfig>,
    ) {
        use pandora_instruments::ial::{
            DriverFunction, DriverRegistry, FootprintId, InstrumentDriver, InstrumentFamily,
            InstrumentInstance, InstrumentType,
        };
        if enabled {
            if let Some(ep) = endpoint {
                self.meter_5790a_endpoint = Some(ep);
            } else if self.meter_5790a_endpoint.is_none() {
                self.meter_5790a_endpoint = Some(EndpointConfig::Visa {
                    resource: "GPIB0::6::INSTR".to_string(),
                });
            }
        } else {
            self.meter_5790a_endpoint = None;
        }
        if self.bench_setup.is_none() || self.footprint_inventory.is_none() {
            return;
        }
        let reg = DriverRegistry::with_builtin_drivers();
        let ep_summary = self.meter_5790a_endpoint.as_ref().map(|e| e.bus_summary());
        if let (Some(setup), Some(inv)) = (&mut self.bench_setup, &mut self.footprint_inventory) {
            let mut matched = false;
            for inst in &mut setup.instances {
                let Some(fp) = inv.get(&inst.footprint_id) else {
                    continue;
                };
                if matches!(
                    fp.family,
                    InstrumentFamily::Calibrator
                        | InstrumentFamily::Source
                        | InstrumentFamily::Interconnect
                        | InstrumentFamily::Interface
                ) {
                    continue;
                }
                if reg.get(&fp.driver_id).is_some_and(|drv| {
                    drv.metadata()
                        .supported_functions
                        .contains(&DriverFunction::WidebandAc)
                }) {
                    inst.enabled = enabled;
                    if let Some(ref s) = ep_summary {
                        inst.endpoint_override = Some(s.clone());
                    }
                    matched = true;
                }
            }
            if enabled && !matched {
                if let (Ok(fp_id), Some(drv)) = (
                    FootprintId::new("FP_AC_TRANSFER_PRIMARY"),
                    reg.get("fluke_5790a"),
                ) {
                    inv.upsert(Self::footprint_from_meta(fp_id.clone(), drv.metadata()));
                    setup.instances.push(InstrumentInstance {
                        footprint_id: fp_id,
                        instrument_type: InstrumentType::MeasurementReference,
                        enabled: true,
                        selected_spec_interval: None,
                        pre_commands: None,
                        endpoint_override: ep_summary,
                    });
                }
            }
        }
    }

    /// Enables or disables DCC resistance bridge capability in the active IAL bench setup and
    /// synchronizes `mil6010b_endpoint`.
    pub fn set_dcc_bridge_enabled(&mut self, enabled: bool, endpoint: Option<EndpointConfig>) {
        use pandora_instruments::ial::{
            DriverFunction, DriverRegistry, FootprintId, InstrumentDriver, InstrumentInstance,
            InstrumentType,
        };
        if enabled {
            if let Some(ep) = endpoint {
                self.mil6010b_endpoint = Some(ep);
            } else if self.mil6010b_endpoint.is_none() {
                self.mil6010b_endpoint = Some(EndpointConfig::Visa {
                    resource: "GPIB0::15::INSTR".to_string(),
                });
            }
        } else {
            self.mil6010b_endpoint = None;
        }
        if self.bench_setup.is_none() || self.footprint_inventory.is_none() {
            return;
        }
        let reg = DriverRegistry::with_builtin_drivers();
        let ep_summary = self.mil6010b_endpoint.as_ref().map(|e| e.bus_summary());
        if let (Some(setup), Some(inv)) = (&mut self.bench_setup, &mut self.footprint_inventory) {
            let mut matched = false;
            for inst in &mut setup.instances {
                let Some(fp) = inv.get(&inst.footprint_id) else {
                    continue;
                };
                if reg.get(&fp.driver_id).is_some_and(|drv| {
                    drv.metadata()
                        .supported_functions
                        .contains(&DriverFunction::BridgeResistance)
                }) {
                    inst.enabled = enabled;
                    if let Some(ref s) = ep_summary {
                        inst.endpoint_override = Some(s.clone());
                    }
                    matched = true;
                }
            }
            if enabled && !matched {
                if let (Ok(fp_id), Some(drv)) = (
                    FootprintId::new("FP_DCC_BRIDGE_PRIMARY"),
                    reg.get("mil_6010b"),
                ) {
                    inv.upsert(Self::footprint_from_meta(fp_id.clone(), drv.metadata()));
                    setup.instances.push(InstrumentInstance {
                        footprint_id: fp_id,
                        instrument_type: InstrumentType::MeasurementReference,
                        enabled: true,
                        selected_spec_interval: None,
                        pre_commands: None,
                        endpoint_override: ep_summary,
                    });
                }
            }
        }
    }

    /// Returns every duplicate physical endpoint conflict among the active instruments in this
    /// bench configuration (calibrator, primary reference DMM if active, AC transfer standard if
    /// active, and DCC resistance bridge if active).
    pub fn duplicate_endpoint_conflicts(&self) -> Vec<pandora_transport::EndpointConflict> {
        let cal_role = format!(
            "Source Calibrator ({})",
            self.calibrator_family.short_label()
        );
        let mut active: Vec<(&str, &EndpointConfig)> = Vec::with_capacity(4);
        active.push((cal_role.as_str(), &self.calibrator_endpoint));
        if self.has_reference_dmm() {
            let role = match self.primary_dmm {
                PrimaryReferenceDmm::Hp3458A => "Reference Meter (HP 3458A)",
                PrimaryReferenceDmm::Datron1271 => "Reference Meter (Datron 1271)",
                PrimaryReferenceDmm::Datron1281 => "Reference Meter (Datron 1281)",
                PrimaryReferenceDmm::Datron4950 => "Reference Meter (Datron 4950)",
                PrimaryReferenceDmm::Fluke8508a => "Reference Meter (Fluke 8508A)",
                PrimaryReferenceDmm::Keithley2001 => "Reference Meter (Keithley 2001)",
                PrimaryReferenceDmm::Keithley2002 => "Reference Meter (Keithley 2002)",
                PrimaryReferenceDmm::Hp34420a => "Reference Meter (HP 34420A)",
                PrimaryReferenceDmm::Keithley182 => "Reference Meter (Keithley 182)",
                PrimaryReferenceDmm::Keithley2182 => "Reference Meter (Keithley 2182/2182A)",
                PrimaryReferenceDmm::SiglentSdm3065x => "Reference Meter (Siglent SDM3065X)",
            };
            active.push((role, &self.meter_endpoint));
        }
        if self.has_ac_transfer_standard() {
            if let Some(ref ep5790) = self.meter_5790a_endpoint {
                active.push(("AC Transfer Standard (Fluke 5790A)", ep5790));
            }
        }
        if self.has_dcc_bridge() {
            if let Some(ref ep6010) = self.mil6010b_endpoint {
                active.push(("DCC Resistance Bridge (MIL 6010B)", ep6010));
            }
        }
        pandora_transport::detect_duplicate_endpoints(active)
    }

    /// Rejects configurations where two active physical instruments share the same endpoint.
    pub fn validate_unique_endpoints(&self) -> Result<(), String> {
        let conflicts = self.duplicate_endpoint_conflicts();
        if conflicts.is_empty() {
            Ok(())
        } else {
            Err(conflicts
                .into_iter()
                .map(|c| c.message)
                .collect::<Vec<_>>()
                .join("\n"))
        }
    }

    /// Returns a blocking operator message if the requested adjustment workflow is not yet
    /// OEM-validated for live hardware execution and targets a non-simulator endpoint.
    ///
    /// Returns `None` when `adjustment_dry_run` is enabled because Dry-Run mode performs
    /// zero hardware I/O and zero NVM/EEPROM writes.
    pub fn live_adjustment_block_reason(&self, phases: &[CalibrationPhase]) -> Option<String> {
        if self.adjustment_dry_run {
            return None;
        }
        let is_dmm_adjustment = self.operation_mode == OperationMode::ArtifactAdjustment3458A
            || phases.contains(&CalibrationPhase::Meter3458AArtifactCal);
        if is_dmm_adjustment
            && !self.primary_dmm.oem_calibration_validated()
            && !matches!(self.meter_endpoint, EndpointConfig::Simulated { .. })
        {
            return Some(format!(
                "Dry-Run Preview / Simulator Only: {} calibration/adjustment procedure has not yet completed line-by-line OEM manual validation and is blocked on live hardware. Enable Dry-Run Mode above or switch the DMM endpoint to Simulator to preview.",
                self.primary_dmm.label()
            ));
        }

        let is_calibrator_adjustment = (self.operation_mode.writes_nvm()
            && self.operation_mode != OperationMode::ArtifactAdjustment3458A)
            || phases.iter().any(|p| {
                matches!(
                    p,
                    CalibrationPhase::ExternalArtifactCal | CalibrationPhase::WidebandAndBoostCal
                ) || (*p == CalibrationPhase::RangeAdjustment && self.perform_adjustment)
                    || (self.calibrator_family.is_datron()
                        && *p == CalibrationPhase::ZeroCalibration)
            });
        if is_calibrator_adjustment
            && !self.calibrator_family.oem_calibration_validated()
            && !matches!(self.calibrator_endpoint, EndpointConfig::Simulated { .. })
        {
            return Some(format!(
                "Dry-Run Preview / Simulator Only: {} calibration/adjustment procedure has not yet completed line-by-line OEM manual validation and is blocked on live hardware. Enable Dry-Run Mode above or switch the calibrator endpoint to Simulator to preview.",
                self.calibrator_family.label()
            ));
        }
        None
    }
}

impl Default for RunConfiguration {
    fn default() -> Self {
        Self {
            calibrator_endpoint: EndpointConfig::default_calibrator_visa(),
            meter_endpoint: EndpointConfig::default_meter_3458a_visa(),
            user_tags: InstrumentUserTags::default(),
            keep_display_name: InstrumentKeepDisplayFlags::default(),
            operation_mode: OperationMode::BasicCalibration,
            disciplined_transfer_mode: crate::DisciplinedTransferMode::Aba,
            disciplined_role_assignment: crate::DisciplinedRoleAssignment::RefAToDutB,
            disciplined_dut_dmm: PrimaryReferenceDmm::Datron1281,
            disciplined_dut_endpoint: None,
            disciplined_dut_enabled: true,
            swap_standard_dut_roles: false,
            io_timeout_secs: default_io_timeout_secs(),
            io_timeout_ms: None,
            serial_override: None,
            ambient_temp_c: 23.0,
            nplc: 10.0,
            ac_aperture_secs: default_ac_aperture_secs(),
            readings_per_point: 10,
            discard_first_readings: 0,
            samples_to_settle: crate::settling::SamplesToSettleConfig::default(),
            perform_adjustment: false,
            allow_hv_above_100v: false,
            artifact_10v_pos: 10.000_000,
            artifact_10v_neg: -10.000_000,
            artifact_10k_ohm: 10_000.000,
            artifact_1_ohm: 1.000_000,
            extended_standards: ExtendedStandardsConfig::default(),
            artifact_3458a: Artifact3458AConfig::default(),
            artifact_datron1281: ArtifactDatron1281Config::default(),
            artifact_datron4950: ArtifactDatron4950Config::default(),
            artifact_dmm: GenericDmmArtifactConfig::default(),
            enabled_functions: vec!["DCV".to_string()],
            external_shunt_ohms: None,
            cable_harness: CableHarnessMode::IndividualLeads,
            cal_spec_interval: CalInterval::Days90,
            ref_spec_interval: CalInterval::Days90,
            meter_has_opt002: false,
            meter_ref_tier: Meter3458ARefTier::Standard,
            meter_ocomp_mode: MeterOcompMode::On,
            meter_ocomp_delay_secs: default_ocomp_delay_secs(),
            meter_3458a_blank_display: false,
            output_dir: PathBuf::from("reports"),
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: false,
            calibrator_family: CalibratorFamily::Fluke5720A,
            fluke_5440_divider_mode: false,
            fluke_5440_normal_output_first: false,
            post_gate_thermal_settle_secs: 0.0,
            current_post: CurrentPostChoice::Aux,
            ext_guard_enabled: false,
            custom_ref_uncert_ppm: None,
            point_profile: VerificationPointProfile::ServiceManual,
            custom_points: Vec::new(),
            pre_run_calibrator_cmds: String::new(),
            pre_run_meter_cmds: String::new(),
            env_sensor: EnvSensorConfig::default(),
            lab_config: pandora_environmentals::LabConfiguration::default(),
            latest_weather: None,
            lab_env_summary: None,
            dont_stop_on_faults: false,
            adjustments_unlocked: false,
            adjustment_dry_run: false,
            meter_5790a_endpoint: None,
            use_5790a_for_acv: false,
            use_5790a_for_aci: false,
            keep_source_alive_5790a: false,
            a40b_shunt_resistance_override_ohms: None,
            meter_5790a_input: Meter5790AInputChoice::Input1,
            meter_5790a_ext_guard: false,
            meter_5790a_hires: true,
            meter_5790a_dfilt_mode: Meter5790ADfiltMode::Auto,
            meter_5790a_dfilt_restart: Meter5790ADfiltRestart::Auto,
            pre_run_5790a_cmds: String::new(),
            cal_secure_5730a_passcode: String::new(),
            datron_opt_20_acv: true,
            datron_opt_30_hv_1000v: true,
            datron_opt_40_current: true,
            datron_opt_50_resistance: true,
            datron_opt_60_current_10a: false,
            datron_opt_70_wideband: false,
            capture_stage: CaptureStageMode::AsFound,
            fluke_5790_model: pandora_instruments::Fluke5790Model::Fluke5790A,
            global_soak_delay_secs: None,
            uncertainty_budget: crate::uncertainty_budget::UncertaintyBudgetConfig::default(),
            primary_dmm: PrimaryReferenceDmm::Hp3458A,
            datron1271_input_terminal: pandora_instruments::Datron1271InputTerminal::Front,
            datron1271_acv_hires: true,
            datron1271_acv_coupling: pandora_instruments::Datron1271Coupling::AcCoupled,
            datron1271_acv_filter: pandora_instruments::Datron1271AcFilterBand::Auto,
            datron1271_resolution: pandora_instruments::Datron1271Resolution::Res8_5,
            datron1271_true_ohms: true,
            datron1271_guard_mode: pandora_instruments::Datron1271GuardMode::Internal,
            datron1271_selfcorr: true,
            datron4950_input_terminal: pandora_instruments::Datron4950InputTerminal::Front,
            datron4950_acv_hires: true,
            datron4950_acv_coupling: pandora_instruments::Datron4950Coupling::AcCoupled,
            datron4950_acv_filter: pandora_instruments::Datron4950AcFilterBand::Auto,
            datron4950_resolution: pandora_instruments::Datron4950Resolution::Res8_5,
            datron4950_true_ohms: true,
            datron4950_shunt_4953: false,
            datron4950_guard_mode: pandora_instruments::Datron4950GuardMode::Internal,
            datron4950_selfcorr: true,
            fluke8508a_input_terminal: pandora_instruments::Fluke8508aInputTerminal::Front,
            fluke8508a_acv_hires: true,
            fluke8508a_acv_coupling: pandora_instruments::Fluke8508aCoupling::AcCoupled,
            fluke8508a_acv_filter: pandora_instruments::Fluke8508aAcFilterBand::Auto,
            fluke8508a_resolution: pandora_instruments::Fluke8508aResolution::Res8_5,
            fluke8508a_true_ohms: true,
            fluke8508a_guard_mode: pandora_instruments::Fluke8508aGuardMode::Internal,
            datron1281_input_terminal: pandora_instruments::Datron1281InputTerminal::Front,
            datron1281_acv_hires: true,
            datron1281_acv_coupling: pandora_instruments::Datron1281Coupling::AcCoupled,
            datron1281_acv_filter: pandora_instruments::Datron1281AcFilterBand::Auto,
            datron1281_resolution: pandora_instruments::Datron1281Resolution::Res8_5,
            datron1281_true_ohms: true,
            datron1281_guard_mode: pandora_instruments::Datron1281GuardMode::Internal,
            datron1281_selfcorr: true,
            datron1281_dc_filter: false,
            keithley2001_nplc: 10.0,
            keithley2001_ocomp: false,
            keithley2001_preamp_1801: false,
            keithley2001_preamp_filter: pandora_instruments::Keithley1801FilterSpeed::Slow,
            keithley2002_nplc: 10.0,
            keithley2002_ocomp: false,
            keithley2002_autozero_type: pandora_instruments::Keithley2002AutozeroType::Synchronous,
            keithley2002_line_sync: true,
            hp34420a_function: pandora_instruments::Hp34420aFunction::DcVoltsCh1,
            hp34420a_nplc: 10.0,
            hp34420a_filter_enabled: true,
            hp34420a_filter_type: pandora_instruments::Hp34420aFilterType::Both,
            hp34420a_zero_null_enabled: false,
            hp34420a_polarity_reversal: true,
            keithley182_resolution: pandora_instruments::Keithley182Resolution::Digits6_5,
            keithley182_integration_rate:
                pandora_instruments::Keithley182IntegrationRate::Slow100ms,
            keithley182_analog_filter: false,
            keithley182_digital_filter: pandora_instruments::Keithley182DigitalFilter::Medium,
            keithley182_rel_enabled: false,
            keithley182_polarity_reversal: true,
            keithley2182_channel: pandora_instruments::Keithley2182Channel::Ch1,
            keithley2182_analog_filter: false,
            keithley2182_digital_filter: true,
            keithley2182_rel_enabled: false,
            keithley2182_polarity_reversal: true,
            siglent_sdm3065x_nplc: 10.0,
            siglent_sdm3065x_autozero: true,
            siglent_sdm3065x_high_z_10g: false,
            precision_divider: crate::divider::PrecisionDividerProfile::keithley_262_preset(),
            mil6010b_endpoint: None,
            mil6010b_config: pandora_instruments::Mil6010bConfig::default(),
            mil6010b_rs_source: None,
            pre_run_acal_3458a: PreRunAcal3458A::None,
            report_show_abs_units: false,
            mil6010b_in_main_sequencer: false,
            use_mil6010b_for_ohms: false,
            bench_setup: None,
            footprint_inventory: None,
            evaluation_profile: None,
        }
    }
}

impl RunConfiguration {
    pub fn effective_io_timeout_ms(&self) -> u32 {
        self.io_timeout_ms
            .unwrap_or_else(|| {
                self.io_timeout_secs
                    .saturating_mul(1_000)
                    .min(u32::MAX as u64) as u32
            })
            .max(1_000)
    }

    pub fn io_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.effective_io_timeout_ms() as u64)
    }

    pub fn effective_meter_ref_tier(&self) -> Meter3458ARefTier {
        if self.meter_ref_tier == Meter3458ARefTier::Standard && self.meter_has_opt002 {
            Meter3458ARefTier::Opt002
        } else {
            self.meter_ref_tier
        }
    }

    pub fn effective_datron_options(&self) -> Vec<pandora_instruments::datron4708::DatronOption> {
        use pandora_instruments::datron4708::DatronOption;
        let mut opts = vec![DatronOption::Opt10Dcv];
        if self.datron_opt_20_acv {
            opts.push(DatronOption::Opt20Acv);
        }
        if self.datron_opt_30_hv_1000v {
            opts.push(DatronOption::Opt30Hv1000V);
        }
        if self.datron_opt_40_current {
            opts.push(DatronOption::Opt40Current);
        }
        if self.datron_opt_50_resistance {
            opts.push(DatronOption::Opt50Resistance);
        }
        if self.calibrator_family == CalibratorFamily::Datron4808 {
            if self.datron_opt_60_current_10a && self.datron_opt_40_current {
                opts.push(DatronOption::Opt60Current10A);
            }
            if self.datron_opt_70_wideband && self.datron_opt_20_acv {
                opts.push(DatronOption::Opt70Wideband);
            }
        }
        opts
    }
}

pub fn export_editable_points_csv(
    points: &[EditableTestPoint],
    path: &Path,
) -> std::io::Result<PathBuf> {
    use pandora_transport::resolve_app_path;
    let out_path = resolve_app_path(path);
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut w = BufWriter::new(std::fs::File::create(&out_path)?);
    writeln!(w, "enabled,function,label,nominal,freq_hz,range_lock_from,dmm_range,samples,reject_first,uut_spec_ppm,ref_uncert_ppm,nplc,soak_secs,detector")?;
    for p in points {
        let enabled = if p.enabled { "true" } else { "false" };
        let function = &p.function;
        let label = &p.range_token;
        let nominal = p.value;
        let freq_hz = p.freq_hz;

        let range_lock_from = p
            .range_lock_from
            .map(|v| v.to_string())
            .unwrap_or_else(|| "default".to_string());

        let dmm_range = p
            .dmm_range_override
            .map(|v| v.to_string())
            .unwrap_or_else(|| "default".to_string());
        let samples = p
            .samples_override
            .map(|v| v.to_string())
            .unwrap_or_else(|| "default".to_string());
        let reject = p
            .reject_override
            .map(|v| v.to_string())
            .unwrap_or_else(|| "default".to_string());
        let uut_spec = "default";
        let ref_uncert = p
            .custom_ref_uncert_ppm
            .map(|v| v.to_string())
            .unwrap_or_else(|| "default".to_string());
        let nplc = p
            .nplc_override
            .map(|v| v.to_string())
            .unwrap_or_else(|| "default".to_string());
        let soak_secs = p
            .soak_delay_secs
            .map(|v| v.to_string())
            .unwrap_or_else(|| "default".to_string());
        let detector = p.detector_override.short_code();

        writeln!(
            w,
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            enabled,
            crate::csv_escape_text(function),
            crate::csv_escape_text(label),
            nominal,
            freq_hz,
            range_lock_from,
            dmm_range,
            samples,
            reject,
            uut_spec,
            ref_uncert,
            nplc,
            soak_secs,
            crate::csv_escape_text(detector)
        )?;
    }
    Ok(out_path)
}

pub fn import_editable_points_csv(path: &Path) -> Result<Vec<EditableTestPoint>, String> {
    use pandora_transport::resolve_app_path;
    let in_path = resolve_app_path(path);
    let content =
        std::fs::read_to_string(&in_path).map_err(|e| format!("Failed to read CSV: {}", e))?;
    let mut pts = Vec::new();
    for (i, line) in content.lines().enumerate() {
        let line = line.trim();
        if i == 0 || line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() < 11 {
            return Err(format!(
                "Line {}: Expected at least 11 columns, got {}",
                i + 1,
                cols.len()
            ));
        }
        let enabled = cols[0] == "true";
        let function = cols[1].to_string();
        let range_token = cols[2].to_string();
        let value = cols[3]
            .parse::<f64>()
            .map_err(|_| format!("Line {}: Invalid nominal", i + 1))?;
        let freq_hz = cols[4]
            .parse::<f64>()
            .map_err(|_| format!("Line {}: Invalid freq", i + 1))?;

        let parse_opt_f64 = |s: &str| -> Result<Option<f64>, String> {
            let s = s.trim();
            if s == "default" || s.is_empty() {
                Ok(None)
            } else {
                s.parse::<f64>()
                    .map(Some)
                    .map_err(|_| format!("Line {}: Invalid value", i + 1))
            }
        };
        let parse_opt_usize = |s: &str| -> Result<Option<usize>, String> {
            let s = s.trim();
            if s == "default" || s.is_empty() {
                Ok(None)
            } else {
                s.parse::<usize>()
                    .map(Some)
                    .map_err(|_| format!("Line {}: Invalid value", i + 1))
            }
        };

        let range_lock_from = parse_opt_f64(cols[5])?;
        let dmm_range_override = parse_opt_f64(cols[6])?;
        let samples_override = parse_opt_usize(cols[7])?;
        let reject_override = parse_opt_usize(cols[8])?;
        let custom_ref_uncert_ppm = parse_opt_f64(cols[10])?;
        let nplc_override = if cols.len() >= 12 {
            parse_opt_f64(cols[11])?
        } else {
            None
        };
        let soak_delay_secs = if cols.len() >= 13 {
            parse_opt_f64(cols[12])?
        } else {
            None
        };
        let detector_override = if cols.len() >= 14 {
            PointDetectorChoice::from_code(cols[13])
        } else {
            PointDetectorChoice::Auto
        };

        let inferred_unit = match function.trim().to_ascii_uppercase().as_str() {
            "OHM" | "OHMF" | "RES4W" | "RES2W" | "OHM2W" => "OHM",
            "DCI" | "ACI" => "A",
            _ => "V",
        };
        pts.push(EditableTestPoint {
            enabled,
            function,
            range_token,
            value,
            unit: inferred_unit.to_string(),
            freq_hz,
            range_lock_from,
            custom_ref_uncert_ppm,
            dmm_range_override,
            samples_override,
            reject_override,
            nplc_override,
            aper_override: None,
            soak_delay_secs,
            detector_override,
            max_retries: default_point_retries(),
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: SenseModeChoice::Auto,
            mil6010b_override: None,
            source_footprint_id: None,
            zero_null_action: Default::default(),
        });
    }
    Ok(pts)
}

/// Interactive operator confirmation prompt emitted whenever physical leads must change,
/// `3458A ACAL` is recommended, high-voltage (`> 100 V`) is requested, or `CAL_STORE` is about to commit new constants.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum OperatorGate {
    /// Physical test-lead reconfiguration required before energizing the next function group.
    WiringChange {
        group: WiringGroup,
        title: String,
        instructions: String,
    },
    /// HP 3458A internal temperature drifted >= 1.0 C from last `ACAL`.
    AcalRecommended {
        current_temp_c: f64,
        last_acal_temp_c: Option<f64>,
    },
    /// Review `CAL_RPT? CHECK` / `CAL_SHIFT?` output shifts before `CAL_STORE` overwrites `PREVIOUS`
    /// and resets `TW1..TW60` range constants to `1.0`.
    ConfirmCalStore { shift_report: String },
    /// Calibrator internal `DIAG` halted on a detected self-test fault (`STATE? == 2`),
    /// prompting the operator whether to continue (`DIAG CONT` -> `GateDecision::Proceed`)
    /// or abort (`DIAG ABORT` -> `GateDecision::AbortToStandby`).
    DiagnosticFaultHalt {
        substate: String,
        faults: Vec<(u16, String)>,
    },
    /// Interactive high-voltage safety interlock (`> 100 V`) allowing the operator to authorize
    /// high-voltage points in-flight (`Proceed`) or skip them safely (`SkipStep`) without pre-checking a hidden flag.
    ConfirmHighVoltage {
        max_voltage_v: f64,
        function: String,
    },
    /// Explicit operator pause/confirmation gate programmed directly into a Test Point Protocol or PPS script.
    ProtocolStepGate {
        point_label: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wiring_group: Option<WiringGroup>,
    },
}

impl OperatorGate {
    /// Returns `true` when this gate is a physical wiring/connection gate that belongs on the
    /// full-page Block Diagram workspace rather than a floating modal dialog.
    ///
    /// Critical safety gates (`ConfirmHighVoltage`, `ConfirmCalStore`, `DiagnosticFaultHalt`,
    /// `AcalRecommended`, and non-wiring `ProtocolStepGate`) return `false` and remain modal.
    pub fn is_connection_gate(&self) -> bool {
        matches!(
            self,
            Self::WiringChange { .. }
                | Self::ProtocolStepGate {
                    wiring_group: Some(_),
                    ..
                }
        )
    }

    /// Returns the associated [`WiringGroup`] if this gate is a connection gate.
    pub fn wiring_group(&self) -> Option<WiringGroup> {
        match self {
            Self::WiringChange { group, .. } => Some(*group),
            Self::ProtocolStepGate { wiring_group, .. } => *wiring_group,
            _ => None,
        }
    }
}

/// Which calibrator a pending gate belongs to, so a front end shows only that instrument's wiring.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateCalibrator {
    #[default]
    Fluke57xx,
    Datron,
    /// Meter-only step (3458A artifact adjustment): no calibrator is driven.
    NotUsed,
}

/// What the engine knows at the moment it raises an [`OperatorGate`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateContext {
    pub calibrator: GateCalibrator,
    /// True only when the calibrator read back standby immediately before this gate.
    pub standby_confirmed: bool,
    pub simulated: bool,
}

impl GateContext {
    pub const fn standby_label(self) -> &'static str {
        match (self.calibrator, self.standby_confirmed) {
            (GateCalibrator::NotUsed, _) => "CALIBRATOR NOT USED IN THIS STEP",
            (_, true) => "CALIBRATOR VERIFIED IN STANDBY",
            (_, false) => "STANDBY NOT CONFIRMED: CHECK THE CALIBRATOR",
        }
    }
}

/// Operator response to a pending [`OperatorGate`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum GateDecision {
    Proceed,
    /// Confirms leads AND updates the running campaign's [`CableHarnessMode`] on the fly.
    ProceedWithHarness(CableHarnessMode),
    /// Used on `AcalRecommended` to run `ACAL ALL` first and then proceed.
    RunAcalThenProceed,
    SkipStep,
    AbortToStandby,
}

/// Measurement stage of a single streaming sample (`Pre` adjustment/verification vs `Post` adjustment).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SampleStage {
    Settling,
    Pre,
    Post,
}

/// Real-time individual reading emitted immediately after each `TARM SGL` completes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveSampleEvent {
    pub point_label: String,
    pub function: String,
    pub stage: SampleStage,
    pub sample_index: usize,
    pub target_samples: usize,
    pub elapsed_secs: f64,
    pub nominal: f64,
    pub raw_reading: f64,
    pub error_ppm: f64,
    pub spec_ppm: f64,
    pub tur: Option<f64>,
    pub meter_temp_c: Option<f64>,
    #[serde(default)]
    pub env_temp_c: Option<f64>,
    #[serde(default)]
    pub env_rh_pct: Option<f64>,
    #[serde(default)]
    pub env_pressure_hpa: Option<f64>,
    #[serde(default)]
    pub measured_freq_hz: Option<f64>,
}

/// Which instrument's readings make up the `pre_stats` burst of a point record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReadbackSource {
    /// HP 3458A multimeter on a real bus connection.
    #[serde(rename = "hp3458a")]
    Hp3458A,
    /// Fluke 5790 AC measurement standard on a real bus connection.
    #[serde(rename = "fluke5790")]
    Fluke5790A,
    /// The built-in simulator standing in for the HP 3458A.
    #[serde(rename = "simulated_hp3458a")]
    SimulatedHp3458A,
    /// The built-in simulator standing in for the Fluke 5790.
    #[serde(rename = "simulated_fluke5790")]
    SimulatedFluke5790A,
    /// Datron / Wavetek 1271 multimeter on a real bus connection.
    #[serde(rename = "datron1271")]
    Datron1271,
    /// The built-in simulator standing in for the Datron 1271.
    #[serde(rename = "simulated_datron1271")]
    SimulatedDatron1271,
    /// Datron / Wavetek 1281 multimeter on a real bus connection.
    #[serde(rename = "datron1281")]
    Datron1281,
    /// The built-in simulator standing in for the Datron 1281.
    #[serde(rename = "simulated_datron1281")]
    SimulatedDatron1281,
    /// Datron / Wavetek 4950 Multifunction Transfer Standard on a real bus connection.
    #[serde(rename = "datron4950")]
    Datron4950,
    /// The built-in simulator standing in for the Datron 4950.
    #[serde(rename = "simulated_datron4950")]
    SimulatedDatron4950,
    /// Fluke 8508A reference multimeter on a real bus connection.
    #[serde(rename = "fluke8508a")]
    Fluke8508a,
    /// The built-in simulator standing in for the Fluke 8508A.
    #[serde(rename = "simulated_fluke8508a")]
    SimulatedFluke8508a,
    /// Keithley Model 2001 multimeter on a real bus connection.
    #[serde(rename = "keithley2001")]
    Keithley2001,
    /// The built-in simulator standing in for the Keithley 2001.
    #[serde(rename = "simulated_keithley2001")]
    SimulatedKeithley2001,
    /// Keithley Model 2002 8½-digit multimeter on a real bus connection.
    #[serde(rename = "keithley2002")]
    Keithley2002,
    /// The built-in simulator standing in for the Keithley 2002.
    #[serde(rename = "simulated_keithley2002")]
    SimulatedKeithley2002,
    /// HP / Agilent 34420A nanovoltmeter on a real bus connection.
    #[serde(rename = "hp34420a")]
    Hp34420a,
    /// The built-in simulator standing in for the HP / Agilent 34420A.
    #[serde(rename = "simulated_hp34420a")]
    SimulatedHp34420a,
    /// Keithley Model 182 / 182-M nanovoltmeter on a real bus connection.
    #[serde(rename = "keithley182")]
    Keithley182,
    /// The built-in simulator standing in for the Keithley Model 182 / 182-M.
    #[serde(rename = "simulated_keithley182")]
    SimulatedKeithley182,
    /// Keithley Model 2182 / 2182A nanovoltmeter on a real bus connection.
    #[serde(rename = "keithley2182")]
    Keithley2182,
    /// The built-in simulator standing in for the Keithley Model 2182 / 2182A.
    #[serde(rename = "simulated_keithley2182")]
    SimulatedKeithley2182,
    /// Siglent SDM3065X 6½-digit multimeter on a real bus connection.
    #[serde(rename = "siglent_sdm3065x")]
    SiglentSdm3065x,
    /// The built-in simulator standing in for the Siglent SDM3065X.
    #[serde(rename = "simulated_siglent_sdm3065x")]
    SimulatedSiglentSdm3065x,
}

/// Which instrument model or family played which role in one campaign run, as configured when the
/// run started. Labels only: no serial numbers, bus addresses, endpoints or user tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstrumentRoles {
    /// The calibrator or source under verification (for example `Fluke 5720A`).
    #[serde(default)]
    pub source: Option<String>,
    /// The reference meter: `HP 3458A` when it is enabled, otherwise the Fluke 5790 when one is
    /// configured.
    #[serde(default)]
    pub reference_meter: Option<String>,
    /// The AC transfer standard: the Fluke 5790 model when one is configured for the run.
    #[serde(default)]
    pub ac_transfer_standard: Option<String>,
    /// The environment (temperature, humidity, pressure) sensor when it is enabled.
    #[serde(default)]
    pub environment_sensor: Option<String>,
}

/// Completed Pre/Post (or Verification-only) point record for the Results Matrix and PDF Certificate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RangePointResult {
    pub index: usize,
    pub completed_at: DateTime<Utc>,
    pub phase: CalibrationPhase,
    pub function: String,
    pub range_token: String,
    pub point_label: String,
    /// The planned test point (e.g. `1900.0` Ω for the `1.9 kΩ` resistance step); falls back to
    /// `nominal`. The engine programs the calibrator with this same value (a locked-range point
    /// first programs the range's lock value, then steps to this one), so it is also the
    /// programmed value. Placeholder records for skipped or faulted points carry the planned point
    /// here too.
    #[serde(default)]
    pub nominal_setpoint: Option<f64>,
    /// The value the point's statistics are relative to. On Ohms points this is the true
    /// resistance the calibrator reported after programming (`OUT?` on the 57xx family, the
    /// verified readback on the Datron), so it differs slightly from `nominal_setpoint`; on
    /// volts and amps it is the programmed value (the magnitude for AC on the 5790 path) and no
    /// separate calibrator readback is stored. Zero-amplitude points and skipped placeholders carry
    /// `0.0`; faulted placeholders carry the planned value. For a run that
    /// trims a range, this is the post-trim value and the pre-trim one is `pre_stats.nominal`.
    pub nominal: f64,
    pub unit: String,
    pub freq_hz: f64,
    pub spec_ppm: f64,
    pub ref_uncert_ppm: Option<f64>,
    pub tur: Option<f64>,
    pub pre_stats: SampleBurstStats,
    pub post_stats: Option<SampleBurstStats>,
    pub applied_adjustment: Option<f64>,
    pub pre_grade: SpecGrade,
    pub post_grade: Option<SpecGrade>,
    pub pct_of_spec_pre: f64,
    pub pct_of_spec_post: Option<f64>,
    pub notes: String,
    #[serde(default)]
    pub spec_source: String,
    #[serde(default)]
    pub skipped_reason: Option<String>,
    #[serde(default)]
    pub env_temp_c: Option<f64>,
    #[serde(default)]
    pub env_rh_pct: Option<f64>,
    #[serde(default)]
    pub env_pressure_hpa: Option<f64>,
    #[serde(default)]
    pub env_temp_std_c: Option<f64>,
    #[serde(default)]
    pub env_rh_std_pct: Option<f64>,
    #[serde(default)]
    pub env_pressure_std_hpa: Option<f64>,
    #[serde(default)]
    pub env_sample_count: usize,
    #[serde(default)]
    pub env_temp_samples_c: Vec<f64>,
    #[serde(default)]
    pub env_rh_samples_pct: Vec<f64>,
    #[serde(default)]
    pub env_pressure_samples_hpa: Vec<f64>,
    #[serde(default)]
    pub measured_freq_hz: Option<f64>,
    /// Optional operator point/row annotation.
    #[serde(default)]
    pub annotation: Option<String>,
    /// Actual DMM / transfer-standard measurement range used for this point (e.g. `"10 V"`, `"10 kΩ"`, `"22 V (5790A)"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmm_range_label: Option<String>,
    /// Identifier of the campaign run that produced this record; the same on every point of one
    /// run. `None` means the record was written by an earlier release or not made by a run.
    #[serde(default)]
    pub run_id: Option<String>,
    /// Which try produced this record: 1 for the first try, 2 for the first retry, and so on.
    /// `None` means written by an earlier release, or the record is not a measurement result
    /// (skipped or faulted points).
    #[serde(default)]
    pub attempt: Option<u32>,
    /// Capture stage (as-found or as-returned) of the run when the point was measured.
    /// `None` means written by an earlier release.
    #[serde(default)]
    pub capture_stage: Option<CaptureStageMode>,
    /// What the ppm values of `pre_stats` (`errors_ppm`, `mean_ppm`, ...) are relative to: the
    /// nominal value, a zero-reference scale at a zero nominal, or nothing (all zeros). `None`
    /// means written by an earlier release; the same can be read from `pre_stats.nominal` and
    /// `pre_stats.zero_ref_scale`.
    #[serde(default)]
    pub units_basis: Option<UnitsBasis>,
    /// Which instrument's readings are in `pre_stats`. `None` means written by an earlier
    /// release, or the record holds no readings (skipped or faulted points).
    #[serde(default)]
    pub readback_source: Option<ReadbackSource>,
    /// Which instrument model or family played which role in the run that produced this record.
    /// `None` means written by an earlier release.
    #[serde(default)]
    pub instrument_roles: Option<InstrumentRoles>,
    /// Run id of the campaign run whose data is in `post_stats` (the As-Returned run that was
    /// merged onto this row, or the run that produced a record carrying its own post-trim
    /// statistics). `None` when there is no `post_stats`, or the row was written by an earlier release.
    #[serde(default)]
    pub post_run_id: Option<String>,
    /// Attempt of that run's record (see `attempt`). `None` when unknown.
    #[serde(default)]
    pub post_attempt: Option<u32>,
    /// As-Returned results this row held before a later As-Returned run replaced them, oldest
    /// first. `post_stats` always holds the latest. Plots and certificates use the latest only; the results table marks the row and the results CSV
    /// lists them as `superseded` rows. Absent in the file when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded_post: Vec<SupersededPostStage>,
    /// Seconds between the last environment reading used for this record and `completed_at`: how
    /// stale the `env_*` values were. The reading time is when the sensor value was received (or
    /// generated, in simulation), not when it was last polled. `None` when the record has no
    /// environment values, or was written by an earlier release.
    #[serde(default)]
    pub env_age_secs: Option<f64>,
    /// Stable identifier of the protocol point (function, range, target, frequency), the same on
    /// every run of the same plan and independent of `index`. Empty means written by an earlier
    /// release. See [`point_id_for`].
    #[serde(default)]
    pub point_id: String,
    /// When the readings in `pre_stats` were taken. `None` means written by an earlier release,
    /// or the record holds no readings (skipped or faulted points).
    #[serde(default)]
    pub readback_at: Option<DateTime<Utc>>,
    /// Tries of this point that failed before the one that produced this record (or before the
    /// point was given up), oldest first. Absent in the file when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_attempts: Vec<FailedAttempt>,
    /// Capture-time hardware context (participating Footprints, SI ranges, mode flags) used by
    /// the live post-capture uncertainty recalculation engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_context: Option<crate::live_eval::CaptureHardwareContext>,
    /// Complete audit trail for points captured in [`OperationMode::DisciplinedCalibration`],
    /// preserving raw REF (and optional REF_POST) statistics, true source value, applied source
    /// correction, and transfer stability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disciplined_audit: Option<DisciplinedTransferAudit>,
    /// Stored hardware Zero NULL offset read back from the DMM when `ZeroNullAction::Enable`
    /// was executed on or carried into this point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero_null_offset: Option<f64>,
}

/// Auditable transfer record stored on [`RangePointResult`] when captured in
/// [`OperationMode::DisciplinedCalibration`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisciplinedTransferAudit {
    pub transfer_mode: crate::DisciplinedTransferMode,
    /// Reference DMM pre-pass (or synchronous) burst statistics measuring the transfer source.
    pub ref_stats: SampleBurstStats,
    /// Optional Reference DMM post-pass burst statistics for A-B-A drift bracketing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_post_stats: Option<SampleBurstStats>,
    /// True source value determined by the Reference DMM (interpolated midpoint for A-B-A).
    pub ref_true_value: f64,
    /// Source error relative to nominal in ppm cancelled out of the DUT reading.
    pub source_correction_ppm: f64,
    /// Footprint ID or label of the Reference DMM used for source characterization.
    #[serde(default)]
    pub ref_footprint_id: String,
    /// Measured A-B-A transfer drift `|REF_POST - REF_PRE|` in ppm (0 for single-pass / sync).
    #[serde(default)]
    pub transfer_stability_ppm: f64,
}

impl DisciplinedTransferAudit {
    /// Computes a disciplined transfer result from raw Reference DMM burst(s) and DUT DMM raw
    /// readings, returning `(corrected_dut_stats, combined_ref_uncert_ppm, audit)`.
    ///
    /// * `Aba`: `V_true = 0.5 * (REF_PRE.mean + REF_POST.mean)` and
    ///   `u_stability = |REF_POST.mean - REF_PRE.mean| / (|V_true| * sqrt(12)) * 1e6` (k=1 -> *2 for k=2).
    /// * `Ab` / `SynchronousParallel`: `V_true = REF.mean` and `u_stability = 0` (or caller's floor).
    /// * Combined transfer uncertainty (k=2, ppm):
    ///   `sqrt(u_ref_meter^2 + u_typeA_ref^2 + u_transfer_stability_k2^2)` (DUT Type A is folded in
    ///   by `SampleBurstStats::compute_with_type_b_and_scale`).
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_transfer(
        transfer_mode: crate::DisciplinedTransferMode,
        nominal: f64,
        ref_stats: SampleBurstStats,
        ref_post_stats: Option<SampleBurstStats>,
        dut_raw_readings: Vec<f64>,
        discard_first: usize,
        ref_meter_uncert_ppm: Option<f64>,
        ref_footprint_id: impl Into<String>,
    ) -> (SampleBurstStats, Option<f64>, Self) {
        let (v_true, stability_ppm) = match &ref_post_stats {
            Some(post) if transfer_mode == crate::DisciplinedTransferMode::Aba => {
                let mid = 0.5 * (ref_stats.mean + post.mean);
                let drift = if mid.abs() > 1e-15 {
                    ((post.mean - ref_stats.mean).abs() / mid.abs()) * 1e6
                } else {
                    0.0
                };
                (mid, drift)
            }
            _ => (ref_stats.mean, 0.0),
        };
        let source_correction_ppm = if nominal.abs() > 1e-15 {
            ((v_true - nominal) / nominal.abs()) * 1e6
        } else {
            0.0
        };
        // Expanded k=2 transfer uncertainty excluding DUT Type A (which compute_with_type_b adds):
        // u_transfer_k2 = sqrt(u_ref_meter_k2^2 + u_typeA_ref_k2^2 + (2 * stability / sqrt(12))^2)
        let u_ref_a_k2 = match &ref_post_stats {
            Some(post) if transfer_mode == crate::DisciplinedTransferMode::Aba => {
                0.5 * ref_stats.expanded_u_k2_ppm.hypot(post.expanded_u_k2_ppm)
            }
            _ => ref_stats.expanded_u_k2_ppm,
        };
        let u_stab_k2 = 2.0 * (stability_ppm / 12.0_f64.sqrt());
        let combined_ref_uncert_ppm =
            ref_meter_uncert_ppm.map(|u_ref_m| u_ref_m.hypot(u_ref_a_k2).hypot(u_stab_k2));

        let dut_stats = SampleBurstStats::compute_with_discard_and_scale(
            v_true,
            None,
            dut_raw_readings,
            discard_first,
            combined_ref_uncert_ppm,
        );
        let audit = Self {
            transfer_mode,
            ref_stats,
            ref_post_stats,
            ref_true_value: v_true,
            source_correction_ppm,
            ref_footprint_id: ref_footprint_id.into(),
            transfer_stability_ppm: stability_ppm,
        };
        (dut_stats, combined_ref_uncert_ppm, audit)
    }
}

/// One failed try of a point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FailedAttempt {
    /// Try number, 1 for the first try (as `RangePointResult::attempt`).
    pub attempt: u32,
    /// When the try failed.
    pub failed_at: DateTime<Utc>,
    /// Why it failed.
    pub reason: String,
}

/// Builds the stable point identifier from the protocol point: function, range, planned target
/// and frequency. The same inputs give the same text on every run, whatever the row number.
pub use pandora_records::point_id_for;

impl RangePointResult {
    /// The point id to show or key by: the stored one, or one built from the point's fields for a
    /// record written by an earlier release.
    pub fn effective_point_id(&self) -> String {
        if self.point_id.is_empty() {
            point_id_for(
                &self.function,
                &self.range_token,
                self.nominal_setpoint.unwrap_or(self.nominal),
                self.freq_hz,
            )
        } else {
            self.point_id.clone()
        }
    }
}

impl RangePointResult {
    /// Text listing the As-Returned results a rerun replaced on this row, oldest first, each with
    /// its run id, time, error and verdict. `None` when the row has no replaced data.
    pub fn superseded_detail(&self) -> Option<String> {
        if self.superseded_post.is_empty() {
            return None;
        }
        let mut out = format!(
            "Earlier As-Returned results replaced by a rerun ({}); the row shows the latest:",
            self.superseded_post.len()
        );
        for st in &self.superseded_post {
            let run = st.run_id.as_deref().unwrap_or("unknown run");
            let attempt = st.attempt.map(|a| format!(" try {a}")).unwrap_or_default();
            out.push_str(&format!(
                "\n  {} - run {run}{attempt}: error {}, {}",
                st.completed_at.format("%Y-%m-%d %H:%M:%S UTC"),
                self.format_error_with_unit(&st.stats, false),
                self.stage_verdict(&st.stats).short_label()
            ));
        }
        Some(out)
    }
}

/// An As-Returned result that a later As-Returned run replaced on the same row of the results.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupersededPostStage {
    /// When that data was taken: the row's `completed_at` at the moment it was replaced. Merging
    /// an As-Returned result always set `completed_at` to the time of that result, so this is the
    /// time of the replaced data, in files from earlier releases too.
    pub completed_at: DateTime<Utc>,
    /// Run id of the replaced data (`post_run_id` of the row at that moment).
    #[serde(default)]
    pub run_id: Option<String>,
    /// Attempt of the replaced data (`post_attempt` of the row at that moment).
    #[serde(default)]
    pub attempt: Option<u32>,
    /// The replaced As-Returned statistics (`post_stats`).
    pub stats: SampleBurstStats,
    /// The replaced grade (`post_grade`).
    pub grade: SpecGrade,
    /// The replaced percentage of specification (`pct_of_spec_post`).
    pub pct_of_spec: f64,
    /// The row's TUR when it was replaced (merging a result that has a TUR overwrites the row's
    /// TUR, so this is the TUR that went with the replaced data unless that result had none).
    pub tur: Option<f64>,
}

impl RunConfiguration {
    /// The instrument roles of a run with this configuration, using the model and family labels
    /// the configuration holds. Contains no serial numbers, addresses or user tags.
    pub fn instrument_roles(&self) -> InstrumentRoles {
        let meter_5790 = self
            .meter_5790a_endpoint
            .is_some()
            .then(|| self.fluke_5790_model.display_name().to_string());
        let reference_meter = if self.has_reference_dmm() {
            Some(self.primary_dmm.label().to_string())
        } else {
            meter_5790.clone()
        };
        InstrumentRoles {
            source: Some(self.calibrator_family.label().to_string()),
            reference_meter,
            ac_transfer_standard: meter_5790,
            environment_sensor: self
                .env_sensor
                .enabled
                .then(|| "LAN THP sensor".to_string()),
        }
    }
}

fn format_si_nominal(val: f64, unit: &str, ascii_units: bool) -> String {
    let abs = val.abs();
    let ohm = if ascii_units { "Ohm" } else { "Ω" };
    let u_up = unit.trim().to_ascii_uppercase();
    let (scale, prefix, base_u) = if u_up == "OHM" || u_up == "Ω" {
        if abs >= 1e6 {
            (1e6, "M", ohm)
        } else if abs >= 1e3 {
            (1e3, "k", ohm)
        } else {
            (1.0, "", ohm)
        }
    } else if u_up == "A" {
        if abs < 1e-3 && abs > 0.0 {
            (1e-6, if ascii_units { "u" } else { "µ" }, "A")
        } else if abs < 1.0 && abs > 0.0 {
            (1e-3, "m", "A")
        } else {
            (1.0, "", "A")
        }
    } else if (u_up == "V") && abs < 1e-3 && abs > 0.0 {
        (1e-6, if ascii_units { "u" } else { "µ" }, "V")
    } else if abs < 1.0 && abs > 0.0 {
        (1e-3, "m", "V")
    } else {
        (1.0, "", "V")
    };
    let scaled = val / scale;
    let s = pandora_instruments::units::format_trimmed_value(scaled, 8);
    format!("{s} {prefix}{base_u}")
}

fn format_freq_compact(freq_hz: f64) -> String {
    if freq_hz >= 1e6 {
        let m = freq_hz / 1e6;
        if (m - m.round()).abs() < 1e-6 {
            format!("{:.0} MHz", m)
        } else {
            format!("{m:.2} MHz")
        }
    } else if freq_hz >= 1e3 {
        let k = freq_hz / 1e3;
        if (k - k.round()).abs() < 1e-6 {
            format!("{:.0} kHz", k)
        } else {
            format!("{k:.2} kHz")
        }
    } else {
        format!("{freq_hz:.0} Hz")
    }
}

impl RangePointResult {
    pub fn effective_grade(&self) -> SpecGrade {
        self.post_grade.unwrap_or(self.pre_grade)
    }

    pub fn effective_ppm(&self) -> f64 {
        self.post_stats
            .as_ref()
            .map(|s| s.mean_ppm)
            .unwrap_or(self.pre_stats.mean_ppm)
    }

    pub fn effective_pct_of_spec(&self) -> f64 {
        self.pct_of_spec_post.unwrap_or(self.pct_of_spec_pre)
    }

    /// Standard metrology function name (`Resistance`, `DC Voltage`, `AC Voltage`, `DC Current`, `AC Current`).
    pub fn human_function_name(&self) -> &'static str {
        match self.function.trim().to_ascii_uppercase().as_str() {
            "DCV" => "DC Voltage",
            "ACV" => "AC Voltage",
            "OHM2W" | "RES2W" => "Resistance (2W)",
            "OHM" | "OHMF" | "RES4W" => "Resistance",
            "DCI" => "DC Current",
            "ACI" => "AC Current",
            _ => "Measurement",
        }
    }

    /// Clean nominal test point label (e.g. `1.9 kΩ`, `100 MΩ`, `10 V`, `200 mV @ 1 kHz`).
    pub fn clean_test_point(&self, ascii_units: bool) -> String {
        let target = self.nominal_setpoint.unwrap_or(self.nominal);
        let base = format_si_nominal(target, &self.unit, ascii_units);
        if self.freq_hz > 0.0 {
            format!("{base} @ {}", format_freq_compact(self.freq_hz))
        } else if self.point_label.contains("Locked") {
            let cal_fn = match self.function.trim().to_ascii_uppercase().as_str() {
                "ACV" | "WB" => pandora_instruments::CalFunction::AcVolts,
                "DCI" => pandora_instruments::CalFunction::DcCurrent,
                "ACI" => pandora_instruments::CalFunction::AcCurrent,
                "OHM2W" | "RES2W" => pandora_instruments::CalFunction::Resistance2W,
                "OHM" | "OHMF" | "RES4W" => pandora_instruments::CalFunction::Resistance4W,
                _ => pandora_instruments::CalFunction::DcVolts,
            };
            let label = if self.range_token.starts_with('R') {
                pandora_instruments::units::human_datron_range_label(cal_fn, &self.range_token)
            } else {
                pandora_instruments::units::human_calibrator_range_label(&self.range_token)
            };
            format!("{base} ({label})")
        } else {
            base
        }
    }

    /// Formats `(uut_output, standard_reading)` in identical SI prefix & 7.5/8.5-digit precision
    /// so UUT actual output and DMM standard reading compare directly digit-for-digit.
    pub fn format_uut_and_standard(
        &self,
        stats: &SampleBurstStats,
        ascii_units: bool,
    ) -> (String, String) {
        let uut_nom = if stats.nominal.is_finite() && stats.nominal != 0.0 {
            stats.nominal
        } else {
            self.nominal
        };
        let ref_abs = uut_nom.abs().max(stats.mean.abs());
        let ohm = if ascii_units { "Ohm" } else { "Ω" };
        let u_up = self.unit.trim().to_ascii_uppercase();
        let (scale, u_lbl, decimals, signed) = if u_up == "OHM" || u_up == "Ω" {
            if stats.is_zero_nominal && ref_abs < 1.0 {
                (1e-3, format!("m{ohm}"), 4, true)
            } else if ref_abs >= 1e6 {
                let dec = if ref_abs >= 50e6 { 5 } else { 6 };
                (1e6, format!("M{ohm}"), dec, false)
            } else if ref_abs >= 1e3 {
                let dec = if ref_abs >= 50e3 { 5 } else { 6 };
                (1e3, format!("k{ohm}"), dec, false)
            } else if ref_abs >= 50.0 {
                (1.0, ohm.to_string(), 5, false)
            } else {
                (1.0, ohm.to_string(), 7, false)
            }
        } else if u_up == "A" {
            let is_dc = self.freq_hz <= 0.0;
            if stats.is_zero_nominal && ref_abs < 1e-6 {
                (1e-9, "nA".to_string(), 3, is_dc)
            } else if ref_abs < 1e-3 && (ref_abs > 0.0 || stats.is_zero_nominal) {
                let mu = if ascii_units { "uA" } else { "µA" };
                (1e-6, mu.to_string(), 4, is_dc)
            } else if ref_abs < 1.0 && ref_abs > 0.0 {
                (1e-3, "mA".to_string(), 5, is_dc)
            } else {
                (1.0, "A".to_string(), 7, is_dc)
            }
        } else {
            let is_dc = self.freq_hz <= 0.0;
            if (ref_abs < 1e-3 && ref_abs > 0.0) || (stats.is_zero_nominal && ref_abs < 1e-3) {
                let mu = if ascii_units { "uV" } else { "µV" };
                (1e-6, mu.to_string(), 4, is_dc)
            } else if ref_abs < 1.0 && ref_abs > 0.0 {
                (1e-3, "mV".to_string(), 5, is_dc)
            } else if ref_abs >= 500.0 {
                (1.0, "V".to_string(), 4, is_dc)
            } else if ref_abs >= 50.0 {
                (1.0, "V".to_string(), 5, is_dc)
            } else {
                (1.0, "V".to_string(), 7, is_dc)
            }
        };

        let uut_s = uut_nom / scale;
        let std_s = stats.mean / scale;
        if signed {
            (
                format!("{uut_s:+.decimals$} {u_lbl}"),
                format!("{std_s:+.decimals$} {u_lbl}"),
            )
        } else {
            (
                format!("{uut_s:.decimals$} {u_lbl}"),
                format!("{std_s:.decimals$} {u_lbl}"),
            )
        }
    }

    /// Expanded ($k=2$, 95%) measurement uncertainty in ppm combining the reference DMM/standard
    /// specification uncertainty and Type A repeatability of the mean.
    pub fn measurement_uncert_ppm(&self, stats: &SampleBurstStats) -> Option<f64> {
        if let Some(u) = stats.full_meas_uncert_ppm {
            return Some(u);
        }
        let u_a = stats.expanded_u_k2_ppm;
        match self.ref_uncert_ppm {
            Some(u_ref) if u_ref.is_finite() && u_ref >= 0.0 => {
                Some((u_ref * u_ref + u_a * u_a).sqrt())
            }
            _ => (stats.effective_kept_count() >= 2).then_some(u_a),
        }
    }

    /// RSS-combined Total Uncertainty (`sqrt(UUT_Spec^2 + DMM_Meas_Uncert^2)`) in ppm,
    /// used as the expanded conformance limit (`|En| <= 1.0`) for pass/fail grading.
    pub fn total_uncertainty_ppm(&self, stats: &SampleBurstStats) -> f64 {
        let u_uut = self.spec_ppm.abs();
        match self.measurement_uncert_ppm(stats) {
            Some(u_dmm) if u_dmm.is_finite() && u_dmm > 0.0 => u_uut.hypot(u_dmm),
            _ => u_uut,
        }
    }

    /// Relative deviation expressed as signed percentage of UUT specification (`effective_mean_ppm / spec_ppm * 100%`).
    pub fn stage_pct_of_uut_spec(&self, stats: &SampleBurstStats) -> f64 {
        let denom = self.spec_ppm.abs().max(1e-9);
        (stats.effective_mean_ppm() / denom) * 100.0
    }

    pub fn stage_pct_of_total_uncert(&self, stats: &SampleBurstStats) -> f64 {
        let tot = self.total_uncertainty_ppm(stats).max(1e-9);
        (stats.effective_mean_ppm() / tot) * 100.0
    }

    /// True when this point was skipped or faulted without being measured,
    /// so it must not be reported with a reading, deviation, grade, or measured count.
    pub fn is_skipped(&self) -> bool {
        self.skipped_reason.is_some()
            || (self.pre_stats.effective_kept_count() == 0
                && self.post_stats.is_none()
                && self.notes.starts_with("FAULT (continued):"))
    }

    /// Reason why this point was not measured, if it was skipped or faulted without a reading.
    pub fn skip_reason_text(&self) -> Option<&str> {
        if let Some(ref s) = self.skipped_reason {
            Some(s.as_str())
        } else if self.pre_stats.effective_kept_count() == 0
            && self.post_stats.is_none()
            && self.notes.starts_with("FAULT (continued):")
        {
            Some(self.notes.as_str())
        } else {
            None
        }
    }

    /// Conformance verdict evaluated directly against the RSS-combined Total Uncertainty
    /// (`sqrt(UUT_Spec^2 + DMM_Meas_Uncert^2)`, i.e. `|En| <= 1.0`):
    /// `|err| <= total_uncertainty_ppm` -> `Pass`, otherwise `Fail`.
    /// TUR is kept as informational telemetry without forcing low-TUR points to `INDET`.
    pub fn stage_verdict(&self, stats: &SampleBurstStats) -> crate::ConformanceVerdict {
        if self.is_skipped() {
            return crate::ConformanceVerdict::NotTested;
        }
        let err = stats.effective_mean_ppm().abs();
        let total_u = self.total_uncertainty_ppm(stats);
        if err <= total_u {
            crate::ConformanceVerdict::Pass
        } else {
            crate::ConformanceVerdict::Fail
        }
    }

    pub fn stage_grade_by_total_uncert(&self, stats: &SampleBurstStats) -> SpecGrade {
        let err = stats.effective_mean_ppm().abs();
        let spec = self.spec_ppm.abs();
        if spec > 0.0 && err > spec {
            let pct_spec = (err / spec) * 100.0;
            if pct_spec > 300.0 {
                SpecGrade::Bad
            } else {
                SpecGrade::Fail
            }
        } else {
            SpecGrade::from_pct_of_spec(self.stage_pct_of_total_uncert(stats))
        }
    }

    /// TUR (`UUT Spec / DMM Measurement Uncertainty`) for the given stage.
    pub fn stage_tur(&self, stats: &SampleBurstStats) -> Option<f64> {
        let u_meas = self.measurement_uncert_ppm(stats)?;
        crate::manual_specs::compute_tur(self.spec_ppm, u_meas)
    }

    /// True when this point is a zero-amplitude test point (`0 V`, `0 Ω`, `0 A`), where deviations
    /// and uncertainties must be presented in physical SI units rather than relative `ppm`.
    pub fn is_zero_point(&self) -> bool {
        self.nominal_setpoint.unwrap_or(self.nominal).abs() <= 1e-15
            || self.pre_stats.is_zero_nominal
    }

    /// Full-scale denominator used internally for zero-point normalization (`zero_ref_scale`).
    pub fn zero_scale(&self, stats: &SampleBurstStats) -> f64 {
        stats
            .zero_ref_scale
            .filter(|v| v.is_finite() && v.abs() > 1e-15)
            .map(f64::abs)
            .unwrap_or(1.0)
    }

    /// Human-readable DUT calibrator range label (e.g. `220 mV`, `11 V`, `1.9 kΩ`, `2.2 A`).
    pub fn human_cal_range(&self, ascii_units: bool) -> String {
        let raw = if self.range_token.starts_with('R') {
            let cal_fn = match self.function.trim().to_ascii_uppercase().as_str() {
                "ACV" => CalFunction::AcVolts,
                "DCI" => CalFunction::DcCurrent,
                "ACI" => CalFunction::AcCurrent,
                "OHM2W" | "RES2W" => CalFunction::Resistance2W,
                "OHM" | "OHMF" | "RES4W" => CalFunction::Resistance4W,
                _ => CalFunction::DcVolts,
            };
            pandora_instruments::units::human_datron_range_label(cal_fn, &self.range_token)
        } else {
            pandora_instruments::units::human_calibrator_range_label(&self.range_token)
        };
        if ascii_units {
            raw.replace('Ω', "Ohm").replace('µ', "u")
        } else {
            raw
        }
    }

    /// Human-readable actual DMM / transfer-standard range used for this measurement point
    /// (e.g. `10 V`, `100 mV`, `10 kΩ`, `200 kΩ`) — value and unit only, without instrument model name.
    pub fn human_dmm_range(&self, ascii_units: bool) -> String {
        let raw = if let Some(ref lbl) = self.dmm_range_label {
            let stripped = strip_dmm_model_from_range_label(lbl);
            if !stripped.is_empty() {
                stripped
            } else {
                self.infer_dmm_range_label()
            }
        } else {
            self.infer_dmm_range_label()
        };
        if ascii_units {
            raw.replace('Ω', "Ohm").replace('µ', "u")
        } else {
            raw
        }
    }
}

/// Strips any leading or trailing instrument model identifier from a recorded DMM range label
/// (e.g. `"K2002 200 kΩ"` -> `"200 kΩ"`, `"5790A 10 V"` -> `"10 V"`, `"22 V (5790A)"` -> `"22 V"`,
/// `"K2002 Auto"` -> `"Auto"`), returning only the range value and unit.
fn strip_dmm_model_from_range_label(raw: &str) -> String {
    let mut s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    if let Some(open) = s.rfind(" (") {
        if s.ends_with(')') {
            s = s[..open].trim();
        }
    }
    let prefixes = [
        "HP 3458A ",
        "HP 34420A ",
        "Keithley 2002 ",
        "Keithley 2001 ",
        "Fluke 8508A ",
        "Fluke 5790A ",
        "Datron 1281 ",
        "Datron 1271 ",
        "Datron 4950 ",
        "Siglent SDM3065X ",
        "3458A ",
        "34420A ",
        "5790A ",
        "K2002 ",
        "K2001 ",
        "2002 ",
        "2001 ",
        "8508A ",
        "1281 ",
        "1271 ",
        "4950 ",
        "SDM3065X ",
    ];
    for p in prefixes {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest.trim();
            break;
        }
    }
    s.to_string()
}

impl RangePointResult {
    fn infer_dmm_range_label(&self) -> String {
        if self.is_skipped() {
            return "—".to_string();
        }
        let mag = self.nominal_setpoint.unwrap_or(self.nominal).abs();
        let fc = self.function.trim().to_ascii_uppercase();
        let fmt_decade = |val: f64, ranges: &[(f64, &str)]| -> String {
            for &(limit, lbl) in ranges {
                if val <= limit * 1.2 + 1e-15 {
                    return lbl.to_string();
                }
            }
            ranges
                .last()
                .map(|(_, l)| (*l).to_string())
                .unwrap_or_else(|| "Auto".to_string())
        };
        let base = match fc.as_str() {
            "DCV" => fmt_decade(
                mag,
                &[
                    (0.1, "100 mV"),
                    (1.0, "1 V"),
                    (10.0, "10 V"),
                    (100.0, "100 V"),
                    (1000.0, "1000 V"),
                ],
            ),
            "ACV" | "WB" | "WBV" => fmt_decade(
                mag,
                &[
                    (0.01, "10 mV"),
                    (0.1, "100 mV"),
                    (1.0, "1 V"),
                    (10.0, "10 V"),
                    (100.0, "100 V"),
                    (1000.0, "1000 V"),
                ],
            ),
            "OHM" | "OHMF" | "OHM2W" | "RES2W" | "RES4W" => fmt_decade(
                mag,
                &[
                    (10.0, "10 Ω"),
                    (100.0, "100 Ω"),
                    (1e3, "1 kΩ"),
                    (10e3, "10 kΩ"),
                    (100e3, "100 kΩ"),
                    (1e6, "1 MΩ"),
                    (10e6, "10 MΩ"),
                    (100e6, "100 MΩ"),
                    (1e9, "1 GΩ"),
                ],
            ),
            "DCI" | "ACI" => fmt_decade(
                mag,
                &[
                    (100e-6, "100 µA"),
                    (1e-3, "1 mA"),
                    (10e-3, "10 mA"),
                    (100e-3, "100 mA"),
                    (1.0, "1 A"),
                    (10.0, "Shunt"),
                ],
            ),
            _ => "Auto".to_string(),
        };
        if let Some(ref roles) = self.instrument_roles {
            if let Some(ref m) = roles.reference_meter {
                let short = if m.contains("3458") {
                    "3458A"
                } else if m.contains("5790") {
                    "5790A"
                } else if m.contains("8508") {
                    "8508A"
                } else if m.contains("1281") {
                    "1281"
                } else if m.contains("1271") {
                    "1271"
                } else if m.contains("4950") {
                    "4950"
                } else if m.contains("2002") {
                    "2002"
                } else if m.contains("2001") {
                    "2001"
                } else if m.contains("34420") {
                    "34420A"
                } else {
                    ""
                };
                if !short.is_empty() {
                    return format!("{short} {base}");
                }
            }
        }
        base
    }

    /// Non-truncated two-line label `(nominal_or_freq, "(cal_range)")` for chart X-axis ticks.
    pub fn chart_tick_two_lines(&self, ascii_units: bool) -> (String, String) {
        let target = self.nominal_setpoint.unwrap_or(self.nominal);
        let base = format_si_nominal(target, &self.unit, ascii_units);
        let line1 = if self.freq_hz > 0.0 {
            format!(
                "{base} @{}",
                format_freq_compact(self.freq_hz).replace(' ', "")
            )
        } else {
            base
        };
        let line2 = format!("({})", self.human_cal_range(ascii_units));
        (line1, line2)
    }

    fn zero_unit_scale_and_label(
        &self,
        stats: &SampleBurstStats,
        ascii_units: bool,
    ) -> (f64, String, usize) {
        let z_scale = self.zero_scale(stats);
        let abs_spec = (self.spec_ppm.abs() * 1e-6) * z_scale;
        let ref_mag = abs_spec.max(stats.mean.abs());
        let ohm = if ascii_units { "Ohm" } else { "Ω" };
        let mu = if ascii_units { "u" } else { "µ" };
        let u_up = self.unit.trim().to_ascii_uppercase();
        if u_up == "OHM" || u_up == "Ω" {
            if ref_mag > 0.0 && ref_mag < 1e-3 {
                (1e-6, format!("{mu}{ohm}"), 2)
            } else if ref_mag < 1.0 {
                (1e-3, format!("m{ohm}"), 3)
            } else {
                (1.0, ohm.to_string(), 4)
            }
        } else if u_up == "A" {
            if ref_mag > 0.0 && ref_mag < 1e-9 {
                (1e-12, "pA".to_string(), 2)
            } else if ref_mag < 1e-6 {
                (1e-9, "nA".to_string(), 2)
            } else if ref_mag < 1e-3 {
                (1e-6, format!("{mu}A"), 3)
            } else {
                (1e-3, "mA".to_string(), 4)
            }
        } else if ref_mag > 0.0 && ref_mag < 1e-7 {
            (1e-9, "nV".to_string(), 2)
        } else if ref_mag < 1e-3 {
            (1e-6, format!("{mu}V"), 2)
        } else if ref_mag < 1.0 {
            (1e-3, "mV".to_string(), 3)
        } else {
            (1.0, "V".to_string(), 4)
        }
    }

    /// Formats a relative ppm value with explicit `ppm` or `%` (`> 500 ppm` -> `%`).
    pub fn format_rel_ppm_or_pct(v_ppm: f64, signed: bool, ascii_units: bool) -> String {
        let pm = if ascii_units { "+/-" } else { "±" };
        if v_ppm.abs() > 500.0 {
            let pct = v_ppm / 10_000.0;
            let dec = if pct.abs() >= 1.0 { 3 } else { 4 };
            let pct = if pct.abs() < 0.5 * 10.0_f64.powi(-(dec as i32)) {
                0.0
            } else {
                pct
            };
            if signed {
                format!("{pct:+.dec$} %")
            } else {
                format!("{pm}{:.dec$} %", pct.abs())
            }
        } else if signed {
            let v = if v_ppm.abs() < 0.005 { 0.0 } else { v_ppm };
            format!("{v:+.2} ppm")
        } else {
            let v = if v_ppm.abs() < 0.005 {
                0.0
            } else {
                v_ppm.abs()
            };
            format!("{pm}{v:.2} ppm")
        }
    }

    /// Formats test point deviation in absolute SI units on zero points, `%` above `±500 ppm`, or `ppm`.
    pub fn format_error_with_unit(&self, stats: &SampleBurstStats, ascii_units: bool) -> String {
        if self.is_zero_point() {
            let (scale, u_lbl, dec) = self.zero_unit_scale_and_label(stats, ascii_units);
            let raw_val = stats.mean / scale;
            let val = if raw_val.abs() < 0.5 * 10.0_f64.powi(-(dec as i32)) {
                0.0
            } else {
                raw_val
            };
            if self.freq_hz > 0.0 {
                format!("{val:.dec$} {u_lbl}")
            } else {
                format!("{val:+.dec$} {u_lbl}")
            }
        } else {
            Self::format_rel_ppm_or_pct(stats.mean_ppm, true, ascii_units)
        }
    }

    /// Formats test point deviation in absolute SI units (`µV`, `mV`, `µA`, `mΩ`, etc.) regardless
    /// of whether the point is zero or non-zero (for the Results table `µV / ppm` toggle).
    pub fn format_error_abs_unit(&self, stats: &SampleBurstStats, ascii_units: bool) -> String {
        if self.is_zero_point() {
            return self.format_error_with_unit(stats, ascii_units);
        }
        let delta = stats.mean - self.nominal;
        let abs_d = delta.abs();
        let base_u = match self.unit.trim().to_ascii_uppercase().as_str() {
            "V" | "VOLT" | "VOLTS" => "V",
            "A" | "AMP" | "AMPS" => "A",
            "OHM" | "OHMS" | "Ω" => {
                if ascii_units {
                    "Ohm"
                } else {
                    "Ω"
                }
            }
            _ => self.unit.trim(),
        };
        let mu = if ascii_units { "u" } else { "µ" };
        let (scale, prefix, dec) = if abs_d < 1.0e-6 {
            (1.0e-9, "n", 2)
        } else if abs_d < 1.0e-3 {
            (1.0e-6, mu, 2)
        } else if abs_d < 1.0 {
            (1.0e-3, "m", 3)
        } else if abs_d < 1.0e3 {
            (1.0, "", 4)
        } else {
            (1.0e3, "k", 4)
        };
        let v = delta / scale;
        format!("{v:+.dec$} {prefix}{base_u}")
    }

    /// Rounds a positive peak amplitude up to a standard metrology axis bound (`1, 2, 2.5, 5 × 10^k`)
    /// so charts and PDF reports use clean symmetric limits (e.g. `±0.05`, `±0.1`, `±0.2`, `±0.25`,
    /// `±0.5`, `±1.0`, `±2.0`, `±2.5`, `±5.0`).
    pub fn nice_standard_symmetric_bound(peak_abs: f64) -> f64 {
        Self::nice_standard_symmetric_bound_with_floor(peak_abs, 0.05)
    }

    /// Rounds a positive peak amplitude up to a standard metrology axis bound (`1, 2, 2.5, 5 × 10^k`)
    /// using a caller-specified minimum positive `floor` (e.g. `0.005` for `%` axes or `1e-6` for
    /// small SI zero-offset axes).
    pub fn nice_standard_symmetric_bound_with_floor(peak_abs: f64, floor: f64) -> f64 {
        let min_floor = if floor.is_finite() && floor > 0.0 {
            floor
        } else {
            0.05
        };
        let target = (peak_abs.abs() * 1.12).max(min_floor);
        if !target.is_finite() {
            return 1.0;
        }
        let exp = target.log10().floor();
        let base = 10.0_f64.powf(exp);
        let frac = target / base;
        let nice_frac = if frac <= 1.0 + 1e-12 {
            1.0
        } else if frac <= 2.0 + 1e-12 {
            2.0
        } else if frac <= 2.5 + 1e-12 {
            2.5
        } else if frac <= 5.0 + 1e-12 {
            5.0
        } else {
            10.0
        };
        nice_frac * base
    }

    /// Formats DMM/standard measurement uncertainty ($k=2$) with explicit unit (`µV`/`mΩ`/`nA`, `%`, or `ppm`).
    pub fn format_dmm_unc_with_unit(&self, stats: &SampleBurstStats, ascii_units: bool) -> String {
        let Some(u_ppm) = self.measurement_uncert_ppm(stats) else {
            return "—".to_string();
        };
        let pm = if ascii_units { "+/-" } else { "±" };
        if self.is_zero_point() {
            let z_scale = self.zero_scale(stats);
            let abs_u = (u_ppm.abs() * 1e-6) * z_scale;
            let (scale, u_lbl, dec) = self.zero_unit_scale_and_label(stats, ascii_units);
            format!("{pm}{:.dec$} {u_lbl}", abs_u / scale)
        } else {
            Self::format_rel_ppm_or_pct(u_ppm.abs(), false, ascii_units)
        }
    }

    /// Formats UUT specification limit with explicit unit (`µV`/`mΩ`/`nA`, `%`, or `ppm`).
    pub fn format_uut_spec_with_unit(&self, stats: &SampleBurstStats, ascii_units: bool) -> String {
        let pm = if ascii_units { "+/-" } else { "±" };
        if self.is_zero_point() {
            let z_scale = self.zero_scale(stats);
            let abs_spec = (self.spec_ppm.abs() * 1e-6) * z_scale;
            let (scale, u_lbl, dec) = self.zero_unit_scale_and_label(stats, ascii_units);
            format!("{pm}{:.dec$} {u_lbl}", abs_spec / scale)
        } else {
            Self::format_rel_ppm_or_pct(self.spec_ppm.abs(), false, ascii_units)
        }
    }

    /// Formats an absolute magnitude `abs_val` using the point's own physical SI unit (`V`, `A`, `Ω`, etc.)
    /// with an auto-scaled engineering prefix (`n`, `µ`, `m`, ` `, `k`, `M`).
    pub fn format_abs_si_magnitude(&self, abs_val: f64, ascii_units: bool) -> String {
        let pm = if ascii_units { "+/-" } else { "±" };
        let base_u = match self.unit.trim().to_ascii_uppercase().as_str() {
            "V" | "VOLT" | "VOLTS" => "V",
            "A" | "AMP" | "AMPS" => "A",
            "OHM" | "OHMS" | "Ω" => {
                if ascii_units {
                    "Ohm"
                } else {
                    "Ω"
                }
            }
            _ => self.unit.trim(),
        };
        let mu = if ascii_units { "u" } else { "µ" };
        let a = abs_val.abs();
        let (scale, prefix, dec) = if a < 1.0e-6 {
            (1.0e-9, "n", 2)
        } else if a < 1.0e-3 {
            (1.0e-6, mu, 2)
        } else if a < 1.0 {
            (1.0e-3, "m", 3)
        } else if a < 1.0e3 {
            (1.0, "", 4)
        } else if a < 1.0e6 {
            (1.0e3, "k", 4)
        } else {
            (1.0e6, "M", 4)
        };
        format!("{pm}{:.dec$} {prefix}{base_u}", a / scale)
    }

    /// Formats DMM/standard measurement uncertainty ($k=2$) in absolute physical SI units.
    pub fn format_dmm_unc_abs_unit(&self, stats: &SampleBurstStats, ascii_units: bool) -> String {
        if self.is_zero_point() {
            return self.format_dmm_unc_with_unit(stats, ascii_units);
        }
        let Some(u_ppm) = self.measurement_uncert_ppm(stats) else {
            return "—".to_string();
        };
        self.format_abs_si_magnitude((u_ppm.abs() * 1e-6) * self.nominal.abs(), ascii_units)
    }

    /// Formats UUT specification limit in absolute physical SI units.
    pub fn format_uut_spec_abs_unit(&self, stats: &SampleBurstStats, ascii_units: bool) -> String {
        if self.is_zero_point() {
            return self.format_uut_spec_with_unit(stats, ascii_units);
        }
        self.format_abs_si_magnitude(
            (self.spec_ppm.abs() * 1e-6) * self.nominal.abs(),
            ascii_units,
        )
    }

    /// Formats RSS Total Uncertainty in absolute physical SI units.
    pub fn format_total_unc_abs_unit(&self, stats: &SampleBurstStats, ascii_units: bool) -> String {
        if self.is_zero_point() {
            return self.format_total_unc_with_unit(stats, ascii_units);
        }
        let tot_ppm = self.total_uncertainty_ppm(stats);
        self.format_abs_si_magnitude((tot_ppm.abs() * 1e-6) * self.nominal.abs(), ascii_units)
    }

    /// Formats RSS Total Uncertainty with explicit unit (`µV`/`mΩ`/`nA`, `%`, or `ppm`).
    pub fn format_total_unc_with_unit(
        &self,
        stats: &SampleBurstStats,
        ascii_units: bool,
    ) -> String {
        let tot_ppm = self.total_uncertainty_ppm(stats);
        let pm = if ascii_units { "+/-" } else { "±" };
        if self.is_zero_point() {
            let z_scale = self.zero_scale(stats);
            let abs_tot = (tot_ppm.abs() * 1e-6) * z_scale;
            let (scale, u_lbl, dec) = self.zero_unit_scale_and_label(stats, ascii_units);
            format!("{pm}{:.dec$} {u_lbl}", abs_tot / scale)
        } else {
            Self::format_rel_ppm_or_pct(tot_ppm.abs(), false, ascii_units)
        }
    }
}

/// Logical grouping of a 5700/5720A calibration constant for Vault filtering and plotting.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ConstantCategory {
    Mainframe,
    RangeTweakTw,
    ExternalArtifactRef,
    Wideband,
    Boost5725A,
}

/// One row of a side-by-side calibration constant comparison in the Cal Data Vault.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstantDiffRow {
    pub id: Option<u16>,
    pub name: String,
    pub category: ConstantCategory,
    pub left_value: Option<f64>,
    pub right_value: Option<f64>,
    pub abs_delta: Option<f64>,
    pub ppm_delta: Option<f64>,
    pub changed: bool,
}

/// Complete comparison result between two constant sets (e.g. `Active EEPROM` vs `PREVIOUS`,
/// `Active` vs `Previous`, or `Backup A` vs `Backup B`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultComparison {
    pub left_label: String,
    pub right_label: String,
    pub total_compared: usize,
    pub changed_count: usize,
    pub rows: Vec<ConstantDiffRow>,
}

/// Simulation impairment knobs adjustable live from the GUI when running on `Simulated`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SimKnobs {
    pub fast_settle: bool,
    pub cal_switch_enabled: bool,
    pub ambient_temp_c: f64,
    pub inject_linear_drift_ppm_per_read: f64,
    pub inject_outlier_every_n: Option<usize>,
}

impl Default for SimKnobs {
    fn default() -> Self {
        Self {
            fast_settle: true,
            cal_switch_enabled: true,
            ambient_temp_c: 23.0,
            inject_linear_drift_ppm_per_read: 0.0,
            inject_outlier_every_n: None,
        }
    }
}

/// Summary of an internal `CAL_CHK` (CalCheck) execution streamed back to the UI & PDF generator.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalCheckSummary {
    pub captured_at_utc: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub cal_date: String,
    pub zero_date: String,
    pub cal_days: u32,
    pub cal_temp_c: f64,
    pub raw_report: String,
    pub shifts: Vec<CalCheckShiftEntry>,
    pub faults: Vec<(u16, String)>,
    #[serde(default)]
    pub history_csv_path: Option<PathBuf>,
    #[serde(default)]
    pub report_title: String,
    #[serde(default)]
    pub report_txt_path: Option<PathBuf>,
    #[serde(default)]
    pub is_cal_report: bool,
}

impl From<CalCheckExecution> for CalCheckSummary {
    fn from(exec: CalCheckExecution) -> Self {
        Self {
            captured_at_utc: exec.captured_at_utc,
            model: exec.model,
            serial: exec.serial,
            firmware: exec.firmware,
            cal_date: exec.cal_date,
            zero_date: exec.zero_date,
            cal_days: exec.cal_days,
            cal_temp_c: exec.cal_temp_c,
            raw_report: exec.raw_report,
            shifts: exec.shifts,
            faults: exec.faults,
            history_csv_path: None,
            report_title: "CalCheck Report (CAL_CHK)".to_string(),
            report_txt_path: None,
            is_cal_report: false,
        }
    }
}

/// Optional pre-sweep `ACAL` (HP 3458A) or internal `Selfcal (*CAL?)` (Datron 1281/1271, Fluke 8508A)
/// before running a Linearity / AC Flatness sweep.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum LinearityPreAcal {
    #[default]
    Off,
    Dcv,
    All,
    Selfcal,
}

impl LinearityPreAcal {
    pub const ALL: [Self; 4] = [Self::Off, Self::Dcv, Self::All, Self::Selfcal];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Dcv => "ACAL DCV",
            Self::All => "ACAL ALL",
            Self::Selfcal => "Selfcal (*CAL?)",
        }
    }

    /// Estimated wall-clock duration on physical bench hardware for operator guidance.
    pub const fn estimated_duration_label(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Dcv => Some("~2.5 min"),
            Self::All => Some("~12–14 min"),
            Self::Selfcal => Some("~2–3 min"),
        }
    }

    /// Estimated wall-clock duration in seconds for live countdown timers (`is_sim` = simulated hardware).
    pub const fn estimated_duration_secs(self, is_sim: bool) -> u64 {
        match self {
            Self::Off => 0,
            Self::Dcv => {
                if is_sim {
                    2
                } else {
                    150
                }
            }
            Self::All => {
                if is_sim {
                    3
                } else {
                    780
                }
            }
            Self::Selfcal => {
                if is_sim {
                    2
                } else {
                    150
                }
            }
        }
    }
}

/// Secondary / multi-meter channel configuration for `DUT Linearity / AC Flatness Sweep` (up to 7 aux meters).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinearityAuxMeter {
    pub enabled: bool,
    pub label: String,
    #[serde(default)]
    pub meter_kind: PrimaryReferenceDmm,
    pub endpoint: EndpointConfig,
    pub nplc: f64,
    /// Optional per-meter resolution label override (e.g. `"7.5d"`, `"8.5d"`, `"6.5d"`)
    /// used by resolution-based DMMs (`Fluke 8508A`, `Datron 1281/1271/4950`, `Keithley 182`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_override: Option<String>,
    pub range_override: Option<f64>,
    #[serde(default)]
    pub pre_acal: LinearityPreAcal,
}

/// Per-point reading captured from an auxiliary meter during a multi-meter Linearity sweep.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinearityMeterReading {
    pub label: String,
    pub measured_mean: f64,
    pub raw_error_ppm_fs: f64,
    pub inl_residual_ppm_fs: f64,
    pub stdev_ppm_fs: f64,
    #[serde(default)]
    pub meter_temp_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raw_readings: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discarded_readings: Vec<f64>,
}

/// Operation mode for low-level interactive GPIB debugging in `GPIB Bus Monitor`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ManualBusOp {
    Write,
    Read,
    Query,
    SerialPoll,
}

/// Pre-run HP 3458A Auto-Calibration (`ACAL`) selection before starting a calibration run.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreRunAcal3458A {
    #[default]
    None,
    Dcv,
    Ac,
    All,
}

impl PreRunAcal3458A {
    pub const ALL: [Self; 4] = [Self::None, Self::Dcv, Self::Ac, Self::All];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None (run without ACAL)",
            Self::Dcv => "DCV (ACAL DCV before run)",
            Self::Ac => "AC (ACAL AC before run)",
            Self::All => "ALL (ACAL ALL before run)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Dcv => "DCV",
            Self::Ac => "AC",
            Self::All => "ALL",
        }
    }

    pub fn to_acal_kind(self) -> Option<pandora_instruments::hp3458a::AcalKind> {
        match self {
            Self::None => None,
            Self::Dcv => Some(pandora_instruments::hp3458a::AcalKind::DcVolts),
            Self::Ac => Some(pandora_instruments::hp3458a::AcalKind::Ac),
            Self::All => Some(pandora_instruments::hp3458a::AcalKind::All),
        }
    }
}

/// Optional secondary programmable resistance source serving as the MIL 6010B DCC Bridge
/// reference standard (`Rs`) or secondary ratiometric calibrator in dual-source DCC setups
/// (e.g., Fluke 5720A as `Reference` + Fluke 5450A or second 5720A as `DUT`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Mil6010bRsSourceConfig {
    #[serde(default)]
    pub enabled: bool,
    pub family: CalibratorFamily,
    pub endpoint: EndpointConfig,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub driver_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint_id: Option<String>,
}

/// Primary reference meter selection for `DUT Linearity` and `DUT AC Flatness` sweeps.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinearityRefMeter {
    #[default]
    Hp3458A,
    Fluke5790A,
    Datron1271,
    Datron1281,
    Datron4950,
    Fluke8508a,
    Keithley2001,
    Keithley2002,
    Hp34420a,
    Keithley182,
    Keithley2182,
    SiglentSdm3065x,
}

impl LinearityRefMeter {
    pub const ALL: [Self; 12] = [
        Self::Hp3458A,
        Self::Fluke5790A,
        Self::Datron1271,
        Self::Datron1281,
        Self::Datron4950,
        Self::Fluke8508a,
        Self::Keithley2001,
        Self::Keithley2002,
        Self::Hp34420a,
        Self::Keithley182,
        Self::Keithley2182,
        Self::SiglentSdm3065x,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hp3458A => "HP 3458A",
            Self::Fluke5790A => "Fluke 5790A",
            Self::Datron1271 => "Datron 1271",
            Self::Datron1281 => "Datron 1281",
            Self::Datron4950 => "Datron 4950",
            Self::Fluke8508a => "Fluke 8508A",
            Self::Keithley2001 => "Keithley 2001",
            Self::Keithley2002 => "Keithley 2002",
            Self::Hp34420a => "HP 34420A",
            Self::Keithley182 => "Keithley 182",
            Self::Keithley2182 => "Keithley 2182/A",
            Self::SiglentSdm3065x => "Siglent SDM3065X",
        }
    }

    pub const fn from_primary_dmm(dmm: PrimaryReferenceDmm) -> Self {
        match dmm {
            PrimaryReferenceDmm::Hp3458A => Self::Hp3458A,
            PrimaryReferenceDmm::Datron1271 => Self::Datron1271,
            PrimaryReferenceDmm::Datron1281 => Self::Datron1281,
            PrimaryReferenceDmm::Datron4950 => Self::Datron4950,
            PrimaryReferenceDmm::Fluke8508a => Self::Fluke8508a,
            PrimaryReferenceDmm::Keithley2001 => Self::Keithley2001,
            PrimaryReferenceDmm::Keithley2002 => Self::Keithley2002,
            PrimaryReferenceDmm::Hp34420a => Self::Hp34420a,
            PrimaryReferenceDmm::Keithley182 => Self::Keithley182,
            PrimaryReferenceDmm::Keithley2182 => Self::Keithley2182,
            PrimaryReferenceDmm::SiglentSdm3065x => Self::SiglentSdm3065x,
        }
    }
}

/// Truncates a continuous setpoint `val` inside `±full_scale` to the resolution of a `source_digits`
/// display (e.g. `+5.49281895 V` on `full_scale = 10.0 V` limited to `5.5` digits -> `+5.492800 V`).
pub fn truncate_to_source_digits(val: f64, full_scale: f64, source_digits: f32) -> f64 {
    if !val.is_finite() || val == 0.0 {
        return 0.0;
    }
    let fs = full_scale.abs().max(1e-12);
    let sd = source_digits.clamp(3.5, 8.5) as f64;
    let has_half_digit = sd.fract() >= 0.25;
    let lsd_exp = if has_half_digit {
        let top_exp = (fs / 3.000_001).log10().ceil() as i32;
        top_exp - (sd.floor() as i32)
    } else {
        let top_exp = fs.log10().floor() as i32;
        top_exp - ((sd.round() as i32) - 1)
    };
    let step = 10f64.powi(lsd_exp);
    let scaled = val / step;
    let q = if scaled >= 0.0 {
        (scaled + 1e-9).floor()
    } else {
        (scaled - 1e-9).ceil()
    };
    if lsd_exp < 0 {
        let inv = 10f64.powi(-lsd_exp);
        q / inv
    } else {
        q * step
    }
}

fn default_linearity_source_digits() -> f32 {
    6.5
}

/// Configuration for DAC / Amplifier INL Linearity & AC Flatness Sweeps (`-FS..+FS` or `10%..100%`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinearitySweepConfig {
    pub function: String,
    pub range_token: String,
    pub full_scale_value: f64,
    pub unit: String,
    pub freq_hz: f64,
    pub start_pct_fs: f64,
    pub stop_pct_fs: f64,
    pub step_count: usize,
    pub randomized_order: bool,
    pub range_lock: bool,
    pub soak_secs: f64,
    pub samples_per_step: usize,
    pub reject_first_samples: usize,
    pub nplc: f64,
    #[serde(default)]
    pub pre_acal: LinearityPreAcal,
    #[serde(default)]
    pub smoothing_window: usize,
    #[serde(default = "default_linearity_source_digits")]
    pub source_digits: f32,
    #[serde(default)]
    pub dmm_range_override: Option<f64>,
    #[serde(default)]
    pub ref_meter: LinearityRefMeter,
    #[serde(default)]
    pub meter_5790a_input: Meter5790AInputChoice,
    #[serde(default)]
    pub meter_5790a_ext_guard: bool,
    #[serde(default = "default_true")]
    pub meter_5790a_hires: bool,
    #[serde(default)]
    pub meter_5790a_dfilt_mode: Meter5790ADfiltMode,
    #[serde(default)]
    pub meter_5790a_dfilt_restart: Meter5790ADfiltRestart,
    #[serde(default)]
    pub pre_run_5790a_cmds: String,
    #[serde(default)]
    pub aux_meters: Vec<LinearityAuxMeter>,
    #[serde(default)]
    pub samples_to_settle: crate::settling::SamplesToSettleConfig,
    /// When enabled, append new sweep points to existing records instead of clearing on rerun.
    #[serde(default)]
    pub keep_data_on_reruns: bool,
    /// When using a Fluke 5440A/B calibrator on ranges `<= ±2.2 V`, enable the internal voltage
    /// divider (`DIVY` on `DIVIDED OUTPUT` posts) and pause for an operator wiring gate first.
    #[serde(default)]
    pub fluke_5440_divider_mode: bool,
}

impl Default for LinearitySweepConfig {
    fn default() -> Self {
        Self {
            function: "DCV".to_string(),
            range_token: "DC11V".to_string(),
            full_scale_value: 10.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            start_pct_fs: -110.0,
            stop_pct_fs: 110.0,
            step_count: 256,
            randomized_order: true,
            range_lock: true,
            soak_secs: 15.0,
            samples_per_step: 16,
            reject_first_samples: 8,
            nplc: 30.0,
            pre_acal: LinearityPreAcal::Dcv,
            smoothing_window: 1,
            source_digits: 6.5,
            dmm_range_override: None,
            ref_meter: LinearityRefMeter::Hp3458A,
            meter_5790a_input: Meter5790AInputChoice::Input1,
            meter_5790a_ext_guard: false,
            meter_5790a_hires: true,
            meter_5790a_dfilt_mode: Meter5790ADfiltMode::Auto,
            meter_5790a_dfilt_restart: Meter5790ADfiltRestart::Auto,
            pre_run_5790a_cmds: String::new(),
            aux_meters: Vec::new(),
            samples_to_settle: crate::settling::SamplesToSettleConfig::default(),
            keep_data_on_reruns: true,
            fluke_5440_divider_mode: false,
        }
    }
}

/// Completed measurement point from a Linearity / AC Flatness sweep.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinearityPointRecord {
    pub step_index: usize,
    pub sweep_order_index: usize,
    pub completed_at: DateTime<Utc>,
    pub function: String,
    pub range_token: String,
    pub pct_full_scale: f64,
    pub nominal: f64,
    pub unit: String,
    pub freq_hz: f64,
    pub measured_mean: f64,
    pub measured_median: f64,
    pub raw_error_ppm_fs: f64,
    pub inl_residual_ppm_fs: f64,
    pub stdev_ppm_fs: f64,
    pub kept_samples: usize,
    pub discarded_samples: usize,
    #[serde(default)]
    pub meter_temp_c: Option<f64>,
    #[serde(default)]
    pub env_temp_c: Option<f64>,
    #[serde(default)]
    pub env_rh_pct: Option<f64>,
    #[serde(default)]
    pub env_pressure_hpa: Option<f64>,
    #[serde(default)]
    pub aux_readings: Vec<LinearityMeterReading>,
    /// All captured kept raw readings for this point.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raw_readings: Vec<f64>,
    /// All captured discarded initial settling readings for this point.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discarded_readings: Vec<f64>,
    /// Optional operator point/row annotation.
    #[serde(default)]
    pub annotation: Option<String>,
    /// Evaluated source / UUT specification limit (ppm), populated by live recalculation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_ppm: Option<f64>,
    /// Evaluated combined reference uncertainty (ppm), populated by live recalculation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_uncert_ppm: Option<f64>,
    /// Evaluated Test Uncertainty Ratio (`spec_ppm / ref_uncert_ppm`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tur: Option<f64>,
    /// Evaluated percentage of specification (`|raw_error_ppm_fs| / spec_ppm * 100`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pct_of_spec: Option<f64>,
    /// Evaluated specification grade for this linearity datapoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<SpecGrade>,
    /// Human-readable source label for the active specification evaluation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_source: Option<String>,
    /// Capture-time hardware context for live post-capture uncertainty recalculation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_context: Option<crate::live_eval::CaptureHardwareContext>,
}

/// Computes ordinary least-squares straight-line INL residuals (`ppm of full_scale`) across DC sweep points
/// (or relative deviation vs mean/1kHz reference on AC sweeps) and updates `inl_residual_ppm_fs` in place
/// for both the primary reference meter and any enabled auxiliary meters.
pub fn compute_best_fit_inl_ppm_fs(points: &mut [LinearityPointRecord], full_scale: f64) {
    let fs = full_scale.abs().max(1e-12);
    if points.len() < 2 {
        for p in points {
            p.inl_residual_ppm_fs = 0.0;
            for aux in &mut p.aux_readings {
                aux.inl_residual_ppm_fs = 0.0;
            }
        }
        return;
    }
    let n = points.len() as f64;
    let x_mean = points.iter().map(|p| p.nominal).sum::<f64>() / n;
    let y_mean = points.iter().map(|p| p.measured_mean).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.nominal - x_mean).powi(2)).sum();
    if sxx > 1e-24 {
        let sxy: f64 = points
            .iter()
            .map(|p| (p.nominal - x_mean) * (p.measured_mean - y_mean))
            .sum();
        let gain = sxy / sxx;
        let offset = y_mean - gain * x_mean;
        for p in points.iter_mut() {
            let fit = gain * p.nominal + offset;
            p.inl_residual_ppm_fs = ((p.measured_mean - fit) / fs) * 1e6;
        }
    } else {
        for p in points.iter_mut() {
            p.inl_residual_ppm_fs = ((p.measured_mean - y_mean) / fs) * 1e6;
        }
    }

    // Also compute per-meter OLS INL residuals for every auxiliary meter channel
    let max_aux = points
        .iter()
        .map(|p| p.aux_readings.len())
        .max()
        .unwrap_or(0);
    for aux_idx in 0..max_aux {
        let valid: Vec<(f64, f64)> = points
            .iter()
            .filter_map(|p| {
                p.aux_readings
                    .get(aux_idx)
                    .map(|a| (p.nominal, a.measured_mean))
            })
            .collect();
        if valid.len() < 2 {
            continue;
        }
        let vn = valid.len() as f64;
        let vx_m = valid.iter().map(|(x, _)| *x).sum::<f64>() / vn;
        let vy_m = valid.iter().map(|(_, y)| *y).sum::<f64>() / vn;
        let vsxx: f64 = valid.iter().map(|(x, _)| (*x - vx_m).powi(2)).sum();
        if vsxx > 1e-24 {
            let vsxy: f64 = valid.iter().map(|(x, y)| (*x - vx_m) * (*y - vy_m)).sum();
            let vgain = vsxy / vsxx;
            let voff = vy_m - vgain * vx_m;
            for p in points.iter_mut() {
                if let Some(aux) = p.aux_readings.get_mut(aux_idx) {
                    let fit = vgain * p.nominal + voff;
                    aux.inl_residual_ppm_fs = ((aux.measured_mean - fit) / fs) * 1e6;
                }
            }
        } else {
            for p in points.iter_mut() {
                if let Some(aux) = p.aux_readings.get_mut(aux_idx) {
                    aux.inl_residual_ppm_fs = ((aux.measured_mean - vy_m) / fs) * 1e6;
                }
            }
        }
    }
}

/// Exports `LinearityPointRecord` sweep data to CSV (`,` delimiter) or xDevs-style DSV (`;` delimiter).
pub fn export_linearity_records(
    records: &[LinearityPointRecord],
    path: &Path,
    semicolon_dsv: bool,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let sep = if semicolon_dsv { ';' } else { ',' };
    let mut w = BufWriter::new(std::fs::File::create(path)?);
    writeln!(
        w,
        "step_index{sep}sweep_order_index{sep}completed_at_utc{sep}function{sep}range_token{sep}pct_full_scale{sep}nominal{sep}unit{sep}freq_hz{sep}measured_mean{sep}measured_median{sep}raw_error_ppm_fs{sep}inl_residual_ppm_fs{sep}stdev_ppm_fs{sep}kept_samples{sep}discarded_samples{sep}meter_temp_c{sep}env_temp_c{sep}env_rh_pct{sep}env_pressure_hpa"
    )?;
    for r in records {
        writeln!(
            w,
            "{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{:.4}{sep}{:.9e}{sep}{}{sep}{:.3}{sep}{:.10e}{sep}{:.10e}{sep}{:+.4}{sep}{:+.4}{sep}{:.4}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}",
            r.step_index,
            r.sweep_order_index,
            r.completed_at.to_rfc3339(),
            crate::csv_escape_text_cell(&r.function, sep),
            crate::csv_escape_text_cell(&r.range_token, sep),
            r.pct_full_scale,
            r.nominal,
            crate::csv_escape_text_cell(&r.unit, sep),
            r.freq_hz,
            r.measured_mean,
            r.measured_median,
            r.raw_error_ppm_fs,
            r.inl_residual_ppm_fs,
            r.stdev_ppm_fs,
            r.kept_samples,
            r.discarded_samples,
            r.meter_temp_c.map(|v| format!("{v:.3}")).unwrap_or_default(),
            r.env_temp_c.map(|v| format!("{v:.3}")).unwrap_or_default(),
            r.env_rh_pct.map(|v| format!("{v:.2}")).unwrap_or_default(),
            r.env_pressure_hpa
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default(),
        )?;
    }
    w.flush()?;
    Ok(())
}

/// Frequency axis spacing mode for `7. DUT AC Flatness` sweeps.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AcFlatnessFreqScale {
    #[default]
    LinearStep,
    Logarithmic,
}

impl AcFlatnessFreqScale {
    pub const ALL: [Self; 2] = [Self::LinearStep, Self::Logarithmic];

    pub const fn label(self) -> &'static str {
        match self {
            Self::LinearStep => "Linear (Step Hz)",
            Self::Logarithmic => "Logarithmic (Log10)",
        }
    }
}

/// Color ramp scale mapping for 2D AC Flatness deviation surfaces and plots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcFlatnessColorScale {
    #[default]
    Linear,
    NonLinear,
}

impl AcFlatnessColorScale {
    pub const ALL: [Self; 2] = [Self::Linear, Self::NonLinear];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::NonLinear => "Non-Linear (<50 ppm)",
        }
    }
}

fn default_freq_log_points() -> usize {
    21
}

/// Minimum HP 3458A `APER` integration time in seconds (`500 ns`, `03458-90014`).
pub const HP3458A_MIN_APER_SECS: f64 = 5.0e-7;
/// Maximum HP 3458A `APER` integration time in seconds (`1.0 s`, `03458-90014`).
pub const HP3458A_MAX_APER_SECS: f64 = 1.0;

pub fn default_ac_aperture_secs() -> f64 {
    0.01
}

fn default_ac_flatness_ref_amp() -> f64 {
    1.0
}

/// Two-parameter (`Amplitude × Frequency`) sweep configuration for `DUT AC Flatness`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcFlatnessSweepConfig {
    pub function: String,
    pub range_token: String,
    pub unit: String,
    pub amp_start: f64,
    pub amp_stop: f64,
    pub amp_step: f64,
    pub freq_start_hz: f64,
    pub freq_stop_hz: f64,
    pub freq_step_hz: f64,
    #[serde(default)]
    pub freq_scale: AcFlatnessFreqScale,
    #[serde(default = "default_freq_log_points")]
    pub freq_log_points: usize,
    #[serde(default = "default_ac_flatness_ref_amp")]
    pub ref_amp: f64,
    pub ref_freq_hz: f64,
    #[serde(default)]
    pub ref_meter: LinearityRefMeter,
    pub range_lock: bool,
    pub soak_secs: f64,
    pub samples_per_step: usize,
    pub reject_first_samples: usize,
    pub nplc: f64,
    /// HP 3458A ACV/ACI aperture integration time in seconds (`5e-7 ..= 1.0` s, default `0.01` s).
    #[serde(default = "default_ac_aperture_secs")]
    pub ac_aperture_secs: f64,
    #[serde(default)]
    pub pre_acal: LinearityPreAcal,
    #[serde(default)]
    pub dmm_range_override: Option<f64>,
    #[serde(default)]
    pub meter_5790a_input: Meter5790AInputChoice,
    #[serde(default)]
    pub meter_5790a_ext_guard: bool,
    #[serde(default = "default_true")]
    pub meter_5790a_hires: bool,
    #[serde(default)]
    pub meter_5790a_dfilt_mode: Meter5790ADfiltMode,
    #[serde(default)]
    pub meter_5790a_dfilt_restart: Meter5790ADfiltRestart,
    #[serde(default)]
    pub pre_run_5790a_cmds: String,
    #[serde(default)]
    pub samples_to_settle: crate::settling::SamplesToSettleConfig,
    /// Color scale mapping for the 2D AC Flatness deviation surface and PDF legend.
    #[serde(default)]
    pub color_scale: AcFlatnessColorScale,
    /// When enabled, keep calibrator output live (skip Standby between sweep points)
    /// whenever the calibrator range does not change (still enters Standby on range changes,
    /// HV >100 V transitions, start, completion, abort, or fault).
    #[serde(default)]
    pub keep_source_live: bool,
    /// When enabled, append new sweep points to existing records instead of clearing on rerun.
    #[serde(default)]
    pub keep_data_on_reruns: bool,
}

impl Default for AcFlatnessSweepConfig {
    fn default() -> Self {
        Self {
            function: "ACV".to_string(),
            range_token: "AUTO".to_string(),
            unit: "V".to_string(),
            amp_start: 1.0,
            amp_stop: 10.0,
            amp_step: 3.0,
            freq_start_hz: 100.0,
            freq_stop_hz: 10_000.0,
            freq_step_hz: 1_000.0,
            freq_scale: AcFlatnessFreqScale::LinearStep,
            freq_log_points: default_freq_log_points(),
            ref_amp: 1.0,
            ref_freq_hz: 1_000.0,
            ref_meter: LinearityRefMeter::Fluke5790A,
            range_lock: false,
            soak_secs: 4.0,
            samples_per_step: 8,
            reject_first_samples: 2,
            nplc: 10.0,
            ac_aperture_secs: default_ac_aperture_secs(),
            pre_acal: LinearityPreAcal::Off,
            dmm_range_override: None,
            meter_5790a_input: Meter5790AInputChoice::Input1,
            meter_5790a_ext_guard: false,
            meter_5790a_hires: true,
            meter_5790a_dfilt_mode: Meter5790ADfiltMode::Auto,
            meter_5790a_dfilt_restart: Meter5790ADfiltRestart::Auto,
            pre_run_5790a_cmds: String::new(),
            samples_to_settle: crate::settling::SamplesToSettleConfig::default(),
            color_scale: AcFlatnessColorScale::Linear,
            keep_source_live: false,
            keep_data_on_reruns: false,
        }
    }
}

fn generate_linear_axis(start: f64, stop: f64, step: f64, max_steps: usize) -> Vec<f64> {
    if !start.is_finite() || !stop.is_finite() {
        return Vec::new();
    }
    let span = stop - start;
    if span.abs() <= 1e-12 || !step.is_finite() || step.abs() <= 1e-12 {
        return vec![start];
    }
    let dir = span.signum();
    let eff_step = step.abs() * dir;
    let mut vals = Vec::new();
    for k in 0..max_steps {
        let v = start + (k as f64) * eff_step;
        if (dir > 0.0 && v > stop + step.abs() * 1e-6)
            || (dir < 0.0 && v < stop - step.abs() * 1e-6)
        {
            break;
        }
        vals.push(v);
    }
    if let Some(&last) = vals.last() {
        if (last - stop).abs() > step.abs() * 1e-4 && vals.len() < max_steps {
            vals.push(stop);
        }
    }
    vals
}

pub(crate) fn generate_logarithmic_axis(start: f64, stop: f64, points: usize) -> Vec<f64> {
    let f0 = start.max(1.0);
    let f1 = stop.max(1.0);
    if !f0.is_finite() || !f1.is_finite() {
        return Vec::new();
    }
    let n = points.clamp(1, 500);
    if n <= 1 || (f1 - f0).abs() <= 1e-9 {
        return vec![f0];
    }
    let l0 = f0.log10();
    let l1 = f1.log10();
    let mut out: Vec<f64> = Vec::with_capacity(n);
    for i in 0..n {
        let t = (i as f64) / ((n - 1) as f64);
        let raw = 10f64.powf(l0 + t * (l1 - l0));
        // Round to integer Hz so calibrator frequency commands never emit fractional Hz
        // (Fluke 57xx / Datron hardware quantizes programmed frequency to integer Hz).
        let rounded = raw.round().max(1.0);
        if out
            .last()
            .map_or(true, |&prev| (prev - rounded).abs() >= 0.5)
        {
            out.push(rounded);
        }
    }
    out
}

impl AcFlatnessSweepConfig {
    /// Default Option 03 Wideband ACV (`WBV`) flatness sweep (`10 Hz .. 30 MHz`, `<= 3 V RMS`,
    /// `50 kHz` reference) using Fluke 5790A/5790B `WBND` input.
    pub fn default_wbv() -> Self {
        Self {
            function: "WBV".to_string(),
            range_token: "AUTO".to_string(),
            unit: "V".to_string(),
            amp_start: 0.1,
            amp_stop: 3.0,
            amp_step: 0.9,
            freq_start_hz: 10.0,
            freq_stop_hz: 30_000_000.0,
            freq_step_hz: 1_000_000.0,
            freq_scale: AcFlatnessFreqScale::Logarithmic,
            freq_log_points: 20,
            ref_amp: 1.0,
            ref_freq_hz: 50_000.0,
            ref_meter: LinearityRefMeter::Fluke5790A,
            range_lock: false,
            soak_secs: 4.0,
            samples_per_step: 8,
            reject_first_samples: 2,
            nplc: 10.0,
            ac_aperture_secs: default_ac_aperture_secs(),
            pre_acal: LinearityPreAcal::Off,
            dmm_range_override: None,
            meter_5790a_input: Meter5790AInputChoice::Wbnd,
            meter_5790a_ext_guard: false,
            meter_5790a_hires: true,
            meter_5790a_dfilt_mode: Meter5790ADfiltMode::Auto,
            meter_5790a_dfilt_restart: Meter5790ADfiltRestart::Auto,
            pre_run_5790a_cmds: String::new(),
            samples_to_settle: crate::settling::SamplesToSettleConfig::default(),
            color_scale: AcFlatnessColorScale::Linear,
            keep_source_live: false,
            keep_data_on_reruns: false,
        }
    }

    pub fn is_wideband(&self) -> bool {
        let up = self.function.trim().to_ascii_uppercase();
        up == "WBV" || up == "WB" || up == "WIDEBAND"
    }
    pub fn generate_amplitudes(&self) -> Vec<f64> {
        generate_linear_axis(
            self.amp_start.abs().max(1e-6),
            self.amp_stop.abs().max(1e-6),
            self.amp_step,
            100,
        )
    }

    pub fn generate_frequencies_hz(&self) -> Vec<f64> {
        generate_linear_axis(
            self.freq_start_hz.max(10.0),
            self.freq_stop_hz.max(10.0),
            self.freq_step_hz,
            250,
        )
    }

    pub fn planned_frequencies_hz(&self) -> Vec<f64> {
        match self.freq_scale {
            AcFlatnessFreqScale::LinearStep => self.generate_frequencies_hz(),
            AcFlatnessFreqScale::Logarithmic => generate_logarithmic_axis(
                self.freq_start_hz.max(10.0),
                self.freq_stop_hz.max(10.0),
                self.freq_log_points,
            ),
        }
    }
}

/// Completed `(Amplitude, Frequency)` measurement point from `7. DUT AC Flatness`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcFlatnessPointRecord {
    pub point_index: usize,
    pub amp_index: usize,
    pub freq_index: usize,
    pub completed_at: DateTime<Utc>,
    pub function: String,
    pub range_token: String,
    pub programmed_amplitude: f64,
    pub unit: String,
    pub programmed_freq_hz: f64,
    #[serde(default)]
    pub measured_freq_hz: Option<f64>,
    pub measured_mean: f64,
    pub measured_median: f64,
    pub abs_error: f64,
    pub error_ppm: f64,
    pub error_pct: f64,
    pub error_db: f64,
    #[serde(default)]
    pub flatness_vs_ref_ppm: Option<f64>,
    pub stdev_ppm: f64,
    #[serde(default)]
    pub ref_uncert_ppm: Option<f64>,
    #[serde(default)]
    pub uut_spec_ppm: Option<f64>,
    #[serde(default)]
    pub pct_of_spec: Option<f64>,
    /// Evaluated Test Uncertainty Ratio (`uut_spec_ppm / ref_uncert_ppm`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tur: Option<f64>,
    /// Evaluated specification grade for this AC flatness datapoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<SpecGrade>,
    /// Human-readable source label for the active specification evaluation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_source: Option<String>,
    pub kept_samples: usize,
    pub discarded_samples: usize,
    #[serde(default)]
    pub meter_temp_c: Option<f64>,
    #[serde(default)]
    pub env_temp_c: Option<f64>,
    #[serde(default)]
    pub env_rh_pct: Option<f64>,
    #[serde(default)]
    pub env_pressure_hpa: Option<f64>,
    /// All captured kept raw readings for this point.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raw_readings: Vec<f64>,
    /// All captured discarded initial settling readings for this point.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discarded_readings: Vec<f64>,
    /// True when this record is the dedicated reference point (`ref_amp`, `ref_freq_hz`)
    /// measured first before the 2D sweep grid.
    #[serde(default)]
    pub is_reference_point: bool,
    /// Optional operator point/row annotation.
    #[serde(default)]
    pub annotation: Option<String>,
    /// Capture-time hardware context for live post-capture uncertainty recalculation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_context: Option<crate::live_eval::CaptureHardwareContext>,
}

impl AcFlatnessPointRecord {
    /// Combined expanded measurement uncertainty $U(k=2)$ in ppm for this AC flatness / WBV point,
    /// combining reference/detector specification uncertainty (`ref_uncert_ppm`, $k=2$) in quadrature
    /// with Type A repeatability of the mean (`2 * stdev_ppm / sqrt(kept_samples)`).
    pub fn combined_uncert_k2_ppm(&self) -> f64 {
        let u_a = if self.stdev_ppm.is_finite() && self.stdev_ppm > 0.0 {
            if self.kept_samples >= 2 {
                2.0 * self.stdev_ppm / (self.kept_samples as f64).sqrt()
            } else {
                self.stdev_ppm.abs()
            }
        } else {
            0.0
        };
        let u_ref = self
            .ref_uncert_ppm
            .filter(|u| u.is_finite() && *u > 0.0)
            .unwrap_or(0.0);
        u_ref.hypot(u_a)
    }
}

/// Converts a linear amplitude gain ratio to dB (`20 * log10(gain)`).
/// Returns `f64::NAN` when `gain` is non-positive or non-finite so callers render a missing value
/// instead of a synthetic floor such as `-360 dB`.
pub fn flatness_gain_db(gain: f64) -> f64 {
    if gain.is_finite() && gain > 0.0 {
        20.0 * gain.log10()
    } else {
        f64::NAN
    }
}

/// Converts a linear amplitude gain ratio to relative deviation in ppm (`(gain - 1) * 1e6`).
/// Returns `None` when `gain` is non-positive or non-finite so invalid/inverted gains are not
/// reported as misleading numeric deviations (e.g. `-1,999,980 ppm`).
pub fn flatness_gain_ppm(gain: f64) -> Option<f64> {
    if gain.is_finite() && gain > 0.0 {
        Some((gain - 1.0) * 1e6)
    } else {
        None
    }
}

/// Recomputes `flatness_vs_ref_ppm` and `error_db` relative to the explicit measured
/// reference point (`is_reference_point == true`), or falls back per-`amp_index` to the point
/// closest to `ref_freq_hz` for legacy datasets without a dedicated reference record.
pub fn recompute_ac_flatness_relative_metrics(
    records: &mut [AcFlatnessPointRecord],
    ref_freq_hz: f64,
) {
    if let Some(ref_rec) = records.iter().find(|r| {
        r.is_reference_point
            && r.measured_mean.is_finite()
            && r.measured_mean > 0.0
            && r.programmed_amplitude.abs() > 1e-12
    }) {
        let ref_ratio = ref_rec.measured_mean / ref_rec.programmed_amplitude.abs();
        if ref_ratio.is_finite() && ref_ratio > 0.0 {
            for r in records.iter_mut() {
                let denom = r.programmed_amplitude.abs().max(1e-12);
                let pt_ratio = r.measured_mean / denom;
                let rel_gain = pt_ratio / ref_ratio;
                r.flatness_vs_ref_ppm = flatness_gain_ppm(rel_gain);
                r.error_db = flatness_gain_db(rel_gain);
            }
            return;
        }
    }

    let max_amp = records.iter().map(|r| r.amp_index).max().unwrap_or(0);
    for a_idx in 0..=max_amp {
        let ref_meas = records
            .iter()
            .filter(|r| {
                r.amp_index == a_idx && r.measured_mean.is_finite() && r.measured_mean > 0.0
            })
            .min_by(|a, b| {
                (a.programmed_freq_hz - ref_freq_hz)
                    .abs()
                    .total_cmp(&(b.programmed_freq_hz - ref_freq_hz).abs())
            })
            .map(|r| (r.programmed_amplitude, r.measured_mean));
        if let Some((prog_a, ref_m)) = ref_meas {
            let denom = prog_a.abs().max(1e-12);
            let ref_ratio = ref_m / denom;
            if ref_ratio.is_finite() && ref_ratio > 0.0 {
                for r in records.iter_mut().filter(|r| r.amp_index == a_idx) {
                    let pt_ratio = r.measured_mean / r.programmed_amplitude.abs().max(1e-12);
                    let rel_gain = pt_ratio / ref_ratio;
                    r.flatness_vs_ref_ppm = flatness_gain_ppm(rel_gain);
                    r.error_db = flatness_gain_db(rel_gain);
                }
            }
        }
    }
}

/// Exports `AcFlatnessPointRecord` 2D sweep data to CSV (`,`) or DSV (`;`).
pub fn export_ac_flatness_records(
    records: &[AcFlatnessPointRecord],
    path: &Path,
    semicolon_dsv: bool,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let sep = if semicolon_dsv { ';' } else { ',' };
    let mut w = BufWriter::new(std::fs::File::create(path)?);
    writeln!(
        w,
        "point_index{sep}amp_index{sep}freq_index{sep}completed_at_utc{sep}function{sep}range_token{sep}programmed_amplitude{sep}unit{sep}programmed_freq_hz{sep}measured_freq_hz{sep}measured_mean{sep}measured_median{sep}abs_error{sep}error_ppm{sep}error_pct{sep}error_db{sep}flatness_vs_ref_ppm{sep}stdev_ppm{sep}ref_uncert_ppm{sep}uut_spec_ppm{sep}pct_of_spec{sep}kept_samples{sep}discarded_samples{sep}meter_temp_c{sep}env_temp_c{sep}env_rh_pct{sep}env_pressure_hpa"
    )?;
    for r in records {
        let err_db_cell = if r.error_db.is_finite() {
            format!("{:+.6}", r.error_db)
        } else {
            String::new()
        };
        writeln!(
            w,
            "{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{:.9e}{sep}{}{sep}{:.3}{sep}{}{sep}{:.10e}{sep}{:.10e}{sep}{:+.10e}{sep}{:+.4}{sep}{:+.6}{sep}{}{sep}{}{sep}{:.4}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}",
            r.point_index,
            r.amp_index,
            r.freq_index,
            r.completed_at.to_rfc3339(),
            crate::csv_escape_text_cell(&r.function, sep),
            crate::csv_escape_text_cell(&r.range_token, sep),
            r.programmed_amplitude,
            crate::csv_escape_text_cell(&r.unit, sep),
            r.programmed_freq_hz,
            r.measured_freq_hz.map(|v| format!("{v:.3}")).unwrap_or_default(),
            r.measured_mean,
            r.measured_median,
            r.abs_error,
            r.error_ppm,
            r.error_pct,
            err_db_cell,
            r.flatness_vs_ref_ppm.map(|v| format!("{v:+.4}")).unwrap_or_default(),
            r.stdev_ppm,
            r.ref_uncert_ppm.map(|v| format!("{v:.4}")).unwrap_or_default(),
            r.uut_spec_ppm.map(|v| format!("{v:.4}")).unwrap_or_default(),
            r.pct_of_spec.map(|v| format!("{v:+.3}")).unwrap_or_default(),
            r.kept_samples,
            r.discarded_samples,
            r.meter_temp_c.map(|v| format!("{v:.3}")).unwrap_or_default(),
            r.env_temp_c.map(|v| format!("{v:.3}")).unwrap_or_default(),
            r.env_rh_pct.map(|v| format!("{v:.2}")).unwrap_or_default(),
            r.env_pressure_hpa.map(|v| format!("{v:.2}")).unwrap_or_default(),
        )?;
    }
    w.flush()?;
    Ok(())
}

/// Portable calibration dataset file saved/loaded via `Save Data` / `Load Data` in `4. Results & Plots`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationDatasetFile {
    #[serde(default = "default_dataset_schema_version")]
    pub schema_version: u32,
    pub saved_at_utc: DateTime<Utc>,
    #[serde(default)]
    pub calibrator_id: String,
    #[serde(default)]
    pub meter_id: String,
    #[serde(default)]
    pub user_tags: InstrumentUserTags,
    #[serde(default)]
    pub lab_env_summary: Option<LabEnvSummary>,
    /// Immutable resolved test plan(s) captured at campaign start (`DESIGN.md` Section 5.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolved_plans: Vec<crate::resolved_plan::ResolvedTestPlan>,
    /// Optional active multi-instrument bench setup (1..8+ footprints).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench_setup: Option<pandora_instruments::ial::BenchSetup>,
    /// Optional persistent footprint inventory referenced by `bench_setup`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint_inventory: Option<pandora_instruments::ial::FootprintInventory>,
    /// Optional post-capture evaluation profile (per-footprint spec selections and overrides).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation_profile: Option<crate::live_eval::EvaluationProfile>,
    /// Full capture-time `RunConfiguration` (settings, instrument configs, endpoints, intervals,
    /// spec grades, and parameters) so importing results restores the exact capture state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_config: Option<Box<RunConfiguration>>,
    pub results: Vec<RangePointResult>,
}

/// One differing setting/instrument/parameter between current app state and an imported dataset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedConfigDiffItem {
    pub field: String,
    pub previous_value: String,
    pub imported_value: String,
}

/// Computes a human-readable diff between the current live `RunConfiguration` and an imported
/// capture-time `RunConfiguration` so the operator sees every changed setting/instrument/parameter.
pub fn diff_run_configurations(
    current: &RunConfiguration,
    imported: &RunConfiguration,
) -> Vec<ImportedConfigDiffItem> {
    let mut diffs = Vec::new();
    let mut push_if = |field: &str, prev: String, next: String| {
        if prev != next {
            diffs.push(ImportedConfigDiffItem {
                field: field.to_string(),
                previous_value: prev,
                imported_value: next,
            });
        }
    };
    push_if(
        "Calibrator Family",
        current.calibrator_family.label().to_string(),
        imported.calibrator_family.label().to_string(),
    );
    push_if(
        "Calibrator Endpoint",
        current.calibrator_endpoint.bus_summary(),
        imported.calibrator_endpoint.bus_summary(),
    );
    push_if(
        "Reference Meter",
        current.primary_dmm.label().to_string(),
        imported.primary_dmm.label().to_string(),
    );
    push_if(
        "Reference Meter Enabled",
        current.has_reference_dmm().to_string(),
        imported.has_reference_dmm().to_string(),
    );
    push_if(
        "Reference Meter Endpoint",
        current.meter_endpoint.bus_summary(),
        imported.meter_endpoint.bus_summary(),
    );
    push_if(
        "Capture Stage",
        format!("{:?}", current.capture_stage),
        format!("{:?}", imported.capture_stage),
    );
    push_if(
        "Operation Mode",
        format!("{:?}", current.operation_mode),
        format!("{:?}", imported.operation_mode),
    );
    push_if(
        "Calibrator Spec Interval",
        format!("{:?}", current.cal_spec_interval),
        format!("{:?}", imported.cal_spec_interval),
    );
    push_if(
        "Reference Spec Interval",
        format!("{:?}", current.ref_spec_interval),
        format!("{:?}", imported.ref_spec_interval),
    );
    push_if(
        "Spec Confidence",
        current
            .uncertainty_budget
            .spec_confidence
            .label()
            .to_string(),
        imported
            .uncertainty_budget
            .spec_confidence
            .label()
            .to_string(),
    );
    push_if(
        "Ambient Temperature (°C)",
        format!("{:.2}", current.ambient_temp_c),
        format!("{:.2}", imported.ambient_temp_c),
    );
    push_if(
        "NPLC / Readings / Discard",
        format!(
            "{} / {} / {}",
            current.nplc, current.readings_per_point, current.discard_first_readings
        ),
        format!(
            "{} / {} / {}",
            imported.nplc, imported.readings_per_point, imported.discard_first_readings
        ),
    );
    push_if(
        "User Tags (Calibrator / Meter / 5790A)",
        format!(
            "{} | {} | {}",
            current.user_tags.calibrator,
            current.user_tags.meter_3458a,
            current.user_tags.meter_5790a
        ),
        format!(
            "{} | {} | {}",
            imported.user_tags.calibrator,
            imported.user_tags.meter_3458a,
            imported.user_tags.meter_5790a
        ),
    );
    push_if(
        "Bench Setup Instruments",
        format!(
            "{} instrument(s)",
            current
                .bench_setup
                .as_ref()
                .map(|b| b.instances.len())
                .unwrap_or(0)
        ),
        format!(
            "{} instrument(s)",
            imported
                .bench_setup
                .as_ref()
                .map(|b| b.instances.len())
                .unwrap_or(0)
        ),
    );
    push_if(
        "Test Points Table Count",
        format!("{} row(s)", current.custom_points.len()),
        format!("{} row(s)", imported.custom_points.len()),
    );
    diffs
}

fn default_dataset_schema_version() -> u32 {
    1
}

/// Saves captured `RangePointResult` records to a JSON dataset file.
pub fn save_calibration_results_file(
    results: &[RangePointResult],
    calibrator_id: &str,
    meter_id: &str,
    user_tags: &InstrumentUserTags,
    path: &Path,
) -> Result<PathBuf, String> {
    save_calibration_results_file_with_plans(results, calibrator_id, meter_id, user_tags, &[], path)
}

/// Saves captured `RangePointResult` records along with the immutable resolved test plan(s)
/// captured for the run(s) in the dataset (`DESIGN.md` Section 5.2).
pub fn save_calibration_results_file_with_plans(
    results: &[RangePointResult],
    calibrator_id: &str,
    meter_id: &str,
    user_tags: &InstrumentUserTags,
    resolved_plans: &[crate::resolved_plan::ResolvedTestPlan],
    path: &Path,
) -> Result<PathBuf, String> {
    save_calibration_results_file_full(
        results,
        calibrator_id,
        meter_id,
        user_tags,
        resolved_plans,
        None,
        None,
        None,
        path,
    )
}

/// Saves captured `RangePointResult` records with resolved plans and optional 0.8.x IAL bench
/// setup, footprint inventory, and active evaluation profile.
#[allow(clippy::too_many_arguments)]
pub fn save_calibration_results_file_full(
    results: &[RangePointResult],
    calibrator_id: &str,
    meter_id: &str,
    user_tags: &InstrumentUserTags,
    resolved_plans: &[crate::resolved_plan::ResolvedTestPlan],
    bench_setup: Option<&pandora_instruments::ial::BenchSetup>,
    footprint_inventory: Option<&pandora_instruments::ial::FootprintInventory>,
    evaluation_profile: Option<&crate::live_eval::EvaluationProfile>,
    path: &Path,
) -> Result<PathBuf, String> {
    let actual_path = pandora_transport::resolve_app_path(path);
    if let Some(parent) = actual_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory: {e}"))?;
        }
    }
    let payload = CalibrationDatasetFile {
        schema_version: crate::record_upgrade::DATASET_SCHEMA_VERSION,
        saved_at_utc: Utc::now(),
        calibrator_id: calibrator_id.to_string(),
        meter_id: meter_id.to_string(),
        user_tags: user_tags.clone(),
        lab_env_summary: LabEnvSummary::from_results(results),
        resolved_plans: resolved_plans.to_vec(),
        bench_setup: bench_setup.cloned(),
        footprint_inventory: footprint_inventory.cloned(),
        evaluation_profile: evaluation_profile.cloned(),
        run_config: None,
        results: results.to_vec(),
    };
    let file =
        std::fs::File::create(&actual_path).map_err(|e| format!("Failed to create file: {e}"))?;
    serde_json::to_writer_pretty(BufWriter::new(file), &payload)
        .map_err(|e| format!("Failed to write JSON dataset: {e}"))?;
    Ok(actual_path)
}

/// Saves captured `RangePointResult` records with resolved plans, IAL context, and full
/// capture-time `RunConfiguration`.
#[allow(clippy::too_many_arguments)]
pub fn save_calibration_results_file_with_config(
    results: &[RangePointResult],
    calibrator_id: &str,
    meter_id: &str,
    user_tags: &InstrumentUserTags,
    resolved_plans: &[crate::resolved_plan::ResolvedTestPlan],
    bench_setup: Option<&pandora_instruments::ial::BenchSetup>,
    footprint_inventory: Option<&pandora_instruments::ial::FootprintInventory>,
    evaluation_profile: Option<&crate::live_eval::EvaluationProfile>,
    run_config: Option<&RunConfiguration>,
    path: &Path,
) -> Result<PathBuf, String> {
    let actual_path = pandora_transport::resolve_app_path(path);
    if let Some(parent) = actual_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory: {e}"))?;
        }
    }
    let payload = CalibrationDatasetFile {
        schema_version: crate::record_upgrade::DATASET_SCHEMA_VERSION,
        saved_at_utc: Utc::now(),
        calibrator_id: calibrator_id.to_string(),
        meter_id: meter_id.to_string(),
        user_tags: user_tags.clone(),
        lab_env_summary: LabEnvSummary::from_results(results),
        resolved_plans: resolved_plans.to_vec(),
        bench_setup: bench_setup.cloned(),
        footprint_inventory: footprint_inventory.cloned(),
        evaluation_profile: evaluation_profile.cloned(),
        run_config: run_config.map(|c| Box::new(c.clone())),
        results: results.to_vec(),
    };
    let file =
        std::fs::File::create(&actual_path).map_err(|e| format!("Failed to create file: {e}"))?;
    serde_json::to_writer_pretty(BufWriter::new(file), &payload)
        .map_err(|e| format!("Failed to write JSON dataset: {e}"))?;
    Ok(actual_path)
}

/// Loads captured `RangePointResult` records from either a `CalibrationDatasetFile` JSON
/// (including `ExportCsvJson` bundles with a `results` array) or a raw `Vec<RangePointResult>` JSON array.
///
/// A file from an earlier release is upgraded in memory (the file is not touched); a file from a
/// newer release is refused. See [`crate::record_upgrade`].
pub fn load_calibration_results_file(path: &Path) -> Result<CalibrationDatasetFile, String> {
    load_calibration_results_file_upgraded(path).map(|(ds, _)| ds)
}

/// Like [`load_calibration_results_file`], and also returns the format version the file was
/// written in (older than [`crate::record_upgrade::DATASET_SCHEMA_VERSION`] means it was upgraded
/// in memory).
pub fn load_calibration_results_file_upgraded(
    path: &Path,
) -> Result<(CalibrationDatasetFile, u32), String> {
    let actual_path = pandora_transport::resolve_app_path(path);
    let content = std::fs::read_to_string(&actual_path)
        .map_err(|e| format!("Failed to read {}: {e}", actual_path.display()))?;
    let raw: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| format!("Invalid calibration results JSON: {e}"))?;
    // Only a plain dataset file keeps its stored environment summary as it is; the bundle and
    // bare-list forms get one computed from the records.
    let plain_dataset = raw
        .as_object()
        .is_some_and(|o| !o.contains_key("config") && !o.contains_key("generated_at_utc"));
    let (upgraded, found) =
        crate::record_upgrade::upgrade_dataset_value(raw).map_err(|e| e.to_string())?;
    let mut ds: CalibrationDatasetFile = serde_json::from_value(upgraded)
        .map_err(|e| format!("Invalid calibration results JSON: {e}"))?;
    if !plain_dataset && ds.lab_env_summary.is_none() {
        ds.lab_env_summary = LabEnvSummary::from_results(&ds.results);
    }
    Ok((ds, found))
}

/// Commands sent from the `egui` UI thread (or headless integration tests) to the Engine worker.
#[derive(Debug, Clone)]
pub enum EngineCommand {
    /// Scan Host VISA resources (`?*::INSTR`).
    ScanVisaResources,
    /// Non-disruptive `Test / Validate Configuration` probe for a single instrument endpoint,
    /// optionally writing a sanitized front-panel display label if the driver supports it.
    ValidateInstrument {
        target_key: String,
        kind: pandora_instruments::InstrumentProbeKind,
        endpoint: EndpointConfig,
        display_label: Option<String>,
        timeout_secs: u64,
    },
    /// Restores normal front-panel display (`DISP ON` / clear text) on a single instrument endpoint.
    RestoreInstrumentDisplay {
        target_key: String,
        kind: pandora_instruments::InstrumentProbeKind,
        endpoint: EndpointConfig,
        timeout_secs: u64,
    },
    /// Connect and run non-invasive identification + status poll on both endpoints.
    ConnectAndPoll {
        config: RunConfiguration,
    },
    /// Safely place calibrator in `STBY`, return 3458A to `TARM AUTO`, send IEEE-488 `GTL`
    /// (Go-To-Local) to unlock physical front panels, and close pooled gateway handles.
    DisconnectBench {
        config: RunConfiguration,
    },
    /// Immediately send `STBY` to the calibrator and abort any active sequence.
    EmergencyStandby,
    /// Run a single phase or an ordered multi-phase campaign.
    StartCampaign {
        config: RunConfiguration,
        phases: Vec<CalibrationPhase>,
    },
    /// Respond to a pending `OperatorGate` modal matched by its monotonic `gate_id`.
    ResolveGate {
        gate_id: u64,
        decision: GateDecision,
    },
    /// Issue a safe `WriteGateMode::ReadOnly` query from the GPIB Console (`target_is_meter`: false=5700, true=3458A).
    ManualReadOnlyQuery {
        config: RunConfiguration,
        target_is_meter: bool,
        query: String,
    },
    /// Issue a safe `WriteGateMode::ReadOnly` query directly to an explicit endpoint (e.g. a configured
    /// `3458aStudy` slot or ad-hoc gateway/PAD from the GPIB Bus Monitor console).
    ManualEndpointQuery {
        request_id: u64,
        endpoint: EndpointConfig,
        label: String,
        is_3458a: bool,
        query: String,
    },
    /// Execute a low-level GPIB `Write`, `Read`, or `Query` from the GPIB Bus Monitor console.
    ManualBusCommand {
        endpoint: EndpointConfig,
        label: String,
        is_3458a: bool,
        op: ManualBusOp,
        payload: String,
        allow_hv_above_100v: bool,
    },
    /// Enable or disable `.jsonl` bus journaling on disk.
    SetJournalPath {
        path: Option<PathBuf>,
    },
    /// Capture a SHA-256-verified 5700/5720/5730A backup to `output_dir`.
    CaptureCalibratorBackup {
        config: RunConfiguration,
    },
    /// Capture a 3458A `CAL?` + optional 2 KB `U132` `MREAD` NVRAM backup to `output_dir`.
    CaptureMeter3458ABackup {
        config: RunConfiguration,
        include_u132_nvram: bool,
    },
    /// Reset `TW1..TW60` range constants to `1.0` via `FORMAT RNG` (captures backup first).
    ResetRangeConstants {
        config: RunConfiguration,
    },
    /// Compare a saved `.cal5700.json` backup against another file (or against its `PREVIOUS` bank when `right_path` is `None`).
    DiffBackups {
        left_path: PathBuf,
        right_path: Option<PathBuf>,
    },
    /// Generate a Landscape A4 PDF calibration/verification certificate on the worker thread.
    GeneratePdfReport {
        results: Vec<RangePointResult>,
        config: RunConfiguration,
        calibrator_id: String,
        meter_id: String,
        output_path: PathBuf,
        /// One certificate stage, or `None` for As-Found plus As-Returned when present.
        stage: Option<crate::report::CertificateStage>,
    },
    /// Export completed `RangePointResult` records to CSV and JSON files.
    ExportCsvJson {
        results: Vec<RangePointResult>,
        csv_path: PathBuf,
        json_path: PathBuf,
        /// Optional up-to-date configuration carrying active 0.8.x `bench_setup`,
        /// `footprint_inventory`, and `evaluation_profile` (falls back to `last_config`).
        config: Option<RunConfiguration>,
    },
    /// Update `SimBench` knobs live during simulated runs.
    UpdateSimKnobs {
        knobs: SimKnobs,
    },
    /// Reload saved `CAL? 72` monitor checkpoint and CSV histories from `log_dir`, optionally
    /// auto-resuming scheduled monitoring if active prior to app restart / OS patching.
    LoadOrResumeCal72Session {
        log_dir: PathBuf,
        allow_auto_resume: bool,
    },
    /// Start or resume continuous multi-3458A `CAL? 72` / `U180` drift monitoring.
    StartCal72Monitor {
        config: Cal72MonitorConfig,
        capture_immediately: bool,
    },
    /// Stop continuous `CAL? 72` monitoring, unlock front panels (`GTL`), and mark checkpoint inactive.
    StopCal72Monitor,
    /// Live-reschedule an active `CAL? 72` monitoring session when the user changes
    /// the scheduled interval (or simulated accelerated tick) without stopping and restarting.
    UpdateCal72Schedule {
        interval_minutes: u32,
        sim_accelerated_secs: u32,
    },
    /// Live-toggle HP 3458A front-panel VFD blanking (`DISP OFF,' '` / `DISP ON`) for a specific
    /// `Pandora-3458A` monitor slot.
    SetCal72SlotDisplayBlank {
        slot_id: String,
        endpoint: EndpointConfig,
        label: String,
        blank_display: bool,
    },
    /// Live-toggle HP 3458A front-panel VFD blanking (`DISP OFF,' '` / `DISP ON`) for the
    /// reference 3458A in `Pandora-57xx` / `Pandora-Datron`.
    SetMeter3458ADisplayBlank {
        endpoint: EndpointConfig,
        blank_display: bool,
    },
    /// Execute a single immediate `CAL? 72` capture cycle across enabled 3458A slots.
    TriggerCal72PollNow {
        config: Cal72MonitorConfig,
    },
    /// Import an external CSV/DSV/TSV/LOG 3458A file (e.g. Ian Johnston WinGPIB, `tin-/3458a_diag`,
    /// xDevs X18, Python, or TestController) into `slot_index` to analyze or start a live session.
    ImportExternalCal72Log {
        config: Cal72MonitorConfig,
        slot_index: usize,
        external_path: PathBuf,
        format: crate::cal72_monitor::ExternalLogFormat,
        merge_with_existing: bool,
        start_session_after_import: bool,
    },
    /// Archive and reset the tracked CSV baseline for `slot_index`.
    ArchiveAndResetCal72Slot {
        config: Cal72MonitorConfig,
        slot_index: usize,
    },
    /// Archive all existing slot CSV logs into a timestamped `archive_<UTC>/` subfolder,
    /// clear baselines to a fresh Day-0 session, and optionally start polling immediately.
    ArchiveAndResetAllCal72 {
        config: Cal72MonitorConfig,
        start_immediately: bool,
    },
    /// Update and persist an operator point/row annotation on a `CAL? 72` sample.
    SetCal72SampleAnnotation {
        slot_id: String,
        sample_index: usize,
        annotation: Option<String>,
    },
    /// Start parallel timed sampling across all active 3458A meters in the Datalogger pane.
    StartDatalogger {
        config: crate::datalogger::DatalogSessionConfig,
    },
    /// Stop parallel Datalogger sampling.
    StopDatalogger,
    /// Read stored `CAL_RPT? CHECK` (`check_set = true`) or `CAL_RPT? CAL` (`check_set = false`)
    /// from the calibrator without running `CAL_CHK`, save `.txt` + `.csv` records, and emit `CalCheckCompleted`.
    ReadCalReport {
        config: RunConfiguration,
        check_set: bool,
    },
    /// Execute routine `CAL_ZERO` internal zero adjustment (~250 s) in `STBY` without password unlock.
    RunZeroAdjustment {
        config: RunConfiguration,
    },
    /// Execute internal `CAL_CHK` (`CalCheck`) on the calibrator in `STBY`, log shifts to
    /// `<model>_<serial>_calcheck_history.csv`, and emit `EngineEvent::CalCheckCompleted`.
    RunCalCheck {
        config: RunConfiguration,
    },
    /// Execute internal `*TST?` + `DIAG` self-diagnostics on the calibrator in `STBY` (`DIAGFLT CONT`).
    RunSelfTest {
        config: RunConfiguration,
    },
    /// Execute targeted Fluke 57xx / 5725A self-diagnostics (`DIAG D5700`, `DIAG ALL`, `DIAG DV5725`, `DIAG DI5725`).
    RunFlukeDiagnostics {
        config: RunConfiguration,
        scope: pandora_instruments::FlukeDiagScope,
    },
    /// Execute an automated DAC / Amplifier INL Linearity sweep.
    StartLinearitySweep {
        config: RunConfiguration,
        sweep: LinearitySweepConfig,
    },
    /// Execute a 2D `(Amplitude × Frequency)` AC Flatness or Option 03 Wideband (`WBV`) sweep.
    StartAcFlatnessSweep {
        config: RunConfiguration,
        sweep: AcFlatnessSweepConfig,
    },
    /// Execute Fluke 5790A / 5790B internal self-test (`*TST?`).
    Run5790ASelfTest {
        config: RunConfiguration,
        include_full_diag: bool,
    },
    /// Start periodic auto-scheduled `CAL_CHK` and/or self-diagnostics for Fluke 57xx and 5790A/5790B.
    StartServiceSchedule {
        config: RunConfiguration,
        schedule: crate::service_scheduler::ServiceScheduleConfig,
    },
    /// Stop active periodic `CAL_CHK` / self-diagnostics auto-schedule.
    StopServiceSchedule,
    /// Live-update interval, sim tick, or task selection of an active service auto-schedule.
    UpdateServiceSchedule {
        schedule: crate::service_scheduler::ServiceScheduleConfig,
    },
    /// Run one service auto-schedule cycle immediately on demand.
    TriggerServiceScheduleNow {
        config: RunConfiguration,
        schedule: crate::service_scheduler::ServiceScheduleConfig,
    },
    /// Execute built-in self-test on the active Primary Reference DMM (`TEST` on HP 3458A,
    /// `*TST?` on Datron 1281/1271/4950, Fluke 8508A, Keithley 2001/2002/2182, HP 34420A, SDM3065X).
    RunDmmSelfTest {
        config: RunConfiguration,
    },
    /// Runs the Fast Confidence Self-Test (`CNFTST?`, ~1 min) on Datron 1281 / 1271 / Fluke 8508A.
    RunDmmConfidenceTest {
        config: RunConfiguration,
    },
    /// Read stored calibration report (`CAL_RPT? ACTIVE|STORED|CONSTS`) from Fluke 5790A / 5790B (extended timeout).
    Read5790ACalReport {
        config: RunConfiguration,
        kind: pandora_instruments::Fluke5790ACalReportKind,
    },
    /// Execute Fluke 5790A / 5790B internal DC Zero routine (`CAL_ZERO`).
    Run5790ADcZero {
        config: RunConfiguration,
    },
    /// Shut down the worker thread cleanly.
    Shutdown,
    ScanGpibBus {
        template_endpoint: EndpointConfig,
        start_pad: u8,
        end_pad: u8,
        probe_idn: bool,
        timeout_ms: u64,
    },
    PrecheckBench {
        config: RunConfiguration,
    },
    /// Pause or resume an active campaign or linearity sweep between points.
    SetPaused {
        paused: bool,
    },
    /// Issue IEEE-488 Selected Device Clear (`SDC` / `clear()`) across configured bench endpoints
    /// and safely park Fluke 5790A on its locked `1000 V` range.
    ClearBusInterfaces {
        config: RunConfiguration,
        extra_endpoint: Option<EndpointConfig>,
    },
    /// Convenience alias clearing configured bench interfaces (`extra_endpoint: None`) and parking 5790A on `1000 V`.
    ClearInterfaces {
        config: RunConfiguration,
    },
    /// Standalone Datron 1281 internal Selfcal (`*CAL?`) with optional `CLRMEM SELF` and `SRCE_CAL?`,
    /// directly accessible from Service & Backups and Adjustments toolbar without full adjustment password.
    RunDatron1281StandaloneSelfcal {
        config: Box<RunConfiguration>,
        passnumber: String,
        clear_selfcal_memory: bool,
        run_source_cal: bool,
        enable_selfcorr_after: bool,
    },
    /// Standalone Datron 1271 / 1281 **Special Internal** calibration (`ENBCAL SPECIAL` -> optional
    /// `CLRMEM SELF` -> optional `SRCE_CAL?` -> `*CAL?` -> `SELFCORR ON` -> `EXITCAL`).
    RunDatronSpecialInternalCal {
        config: Box<RunConfiguration>,
        passnumber: String,
        clear_selfcal_memory: bool,
        run_source_cal: bool,
        enable_selfcorr_after: bool,
        date_stamp: String,
    },
    /// Toggle Datron 1281 `SELFCORR ON` / `SELFCORR OFF` standalone.
    SetDatron1281Selfcorr {
        config: Box<RunConfiguration>,
        enable: bool,
    },
    /// Toggle Wavetek / Datron 4950 `CORRECTN CERTIFIED` / `CORRECTN BASE` standalone.
    SetDatron4950CorrectionMode {
        config: Box<RunConfiguration>,
        certified: bool,
    },
    /// Query MIL 6010B DCC Resistance Bridge status (`Q`).
    QueryMil6010bStatus {
        endpoint: EndpointConfig,
    },
    /// Configure and run a MIL 6010B DCC Resistance Bridge measurement batch.
    StartMil6010bRun {
        endpoint: EndpointConfig,
        bridge_config: pandora_instruments::Mil6010bConfig,
        target_samples: usize,
    },
    /// Place MIL 6010B DCC Resistance Bridge into Standby (`S`).
    StandbyMil6010b {
        endpoint: EndpointConfig,
    },
    /// Poll Fluke 5450A `STAT;` and `VALUE;` live state.
    Fluke5450aPollStatus {
        config: Box<RunConfiguration>,
    },
    /// Toggle Fluke 5450A `2 WIRE COMP` and/or `EXT GUARD` directly.
    Fluke5450aSetControl {
        config: Box<RunConfiguration>,
        two_wire_comp: Option<bool>,
        ext_guard: Option<bool>,
    },
    /// Execute volatile 2-Wire Enhancement on a Fluke 5450A (requires rear-panel CAL switch DISABLED).
    Fluke5450aRunTwoWireEnhancement {
        config: Box<RunConfiguration>,
        dmm_short_ohms: f64,
    },
    /// Program a single non-volatile EAROM resistance constant via SPCAL mode (requires rear-panel CAL switch ENABLED).
    Fluke5450aSpcalAdjust {
        config: Box<RunConfiguration>,
        nominal_ohms: f64,
        actual_ohms: f64,
        two_wire: bool,
    },
    /// Measure a Fluke 5450A cardinal resistance via HP 3458A DMM or MIL 6010B DCC Bridge to populate SPCAL EAROM adjustment.
    Fluke5450aMeasureReference {
        config: Box<RunConfiguration>,
        nominal_ohms: f64,
        two_wire: bool,
        reference: Fluke5450aSpcalReference,
    },
    /// Program the 8-character power-up/status `PERSONALITY` string on a Fluke 5450A.
    Fluke5450aSetPersonality {
        config: Box<RunConfiguration>,
        text: String,
    },
    /// Operator response to the global "Network connection lost" recovery modal.
    ResolveNetworkRecovery {
        action: NetworkRecoveryAction,
    },
}

/// Reference measurement method for Fluke 5450A SPCAL EAROM adjustment routines.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum Fluke5450aSpcalReference {
    /// Operator enters the certified resistance value manually.
    Manual,
    /// Measure the 5450A cardinal automatically using the configured primary reference DMM (e.g. HP 3458A).
    #[default]
    Hp3458ADmm,
    /// Measure the 5450A cardinal automatically using the MIL 6010B DCC Resistance Bridge (1 Ω .. 100 kΩ).
    DccBridge,
}

impl Fluke5450aSpcalReference {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual Entry",
            Self::Hp3458ADmm => "Reference DMM (3458A)",
            Self::DccBridge => "DCC Bridge (MIL 6010B)",
        }
    }

    /// Returns `true` when a Fluke 5450A nominal resistance point is within the MIL 6010B DCC Bridge range (`1 Ω .. 100 kΩ`).
    pub fn dcc_bridge_supports_point(nominal_ohms: f64) -> bool {
        (1.0..=100_000.0).contains(&nominal_ohms)
    }
}

/// Operator action chosen in the global "Network connection lost" modal.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum NetworkRecoveryAction {
    /// Drop stale sockets, reconnect to instruments, poll bench status, and resume pending run.
    ReconnectAndResume,
    /// Reconnect to network/instruments and bring all hardware to safe steady state (0 V / standby / safe meter range).
    ResetEverything,
    /// Abort all pending operations and return to idle/ready state with zero hardware I/O.
    AbortOperations,
}

/// Asynchronous telemetry, progress, and result events streamed from the Engine worker to the UI.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum EngineEvent {
    VisaResourcesDiscovered(Result<Vec<pandora_transport::DiscoveredResource>, String>),
    /// Outcome of a non-disruptive `Test / Validate Configuration` probe for `target_key`.
    InstrumentValidated {
        target_key: String,
        result: pandora_instruments::InstrumentValidationResult,
    },
    /// Outcome of a front-panel display restore (`DISP ON` / clear text) for `target_key`.
    InstrumentDisplayRestored {
        target_key: String,
        ok: bool,
        message: String,
    },
    Bus(BusEvent),
    Log {
        timestamp: DateTime<Utc>,
        level: LogLevel,
        message: String,
    },
    CalibratorState(CalibratorLiveState),
    MeterState(Meter3458ALiveState),
    /// Confirmed or unverified (`None` = `UNKNOWN`) front-panel VFD state (`DISP?`) for the active
    /// HP 3458A reference meter in `Pandora-57xx` / `Pandora-Datron`.
    MeterDisplayState(Option<pandora_instruments::Hp3458ADisplayState>),
    /// Confirmed or unverified (`None` = `UNKNOWN`) front-panel VFD display state (`DISP?`) for a `Pandora-3458A` slot.
    Cal72SlotDisplayState {
        slot_id: String,
        display_state: Option<pandora_instruments::Hp3458ADisplayState>,
    },
    /// Operational transport/connection fault during a `Pandora-3458A` polling cycle.
    /// Logged and surfaced in the UI without polluting `slot_*_cal72.csv` with blank `NaN` rows.
    Cal72SlotFault {
        slot_id: String,
        timestamp_utc: DateTime<Utc>,
        stage: String,
        message: String,
    },
    /// Parallel Datalogger sample batch captured across active 3458A meters.
    DataloggerSamples {
        samples: Vec<crate::datalogger::DatalogSample>,
    },
    /// Live Datalogger worker state (running, paused for scheduled ACAL, status line).
    DataloggerStatus {
        running: bool,
        paused_for_acal: bool,
        status: String,
    },
    BenchDisconnected,
    PhaseStatus {
        phase: Option<CalibrationPhase>,
        step_title: String,
        progress_0_to_1: f32,
        running: bool,
    },
    SettlingCountdown {
        point_label: String,
        remaining_secs: f64,
        total_secs: f64,
    },
    GatePending {
        gate_id: u64,
        gate: OperatorGate,
        context: GateContext,
    },
    LiveSample(LiveSampleEvent),
    /// Emitted once at campaign start with the immutable, SHA-256 sealed resolved test plan
    /// (`DESIGN.md` Section 5.2).
    RunPlanResolved(crate::resolved_plan::ResolvedTestPlan),
    PointCompleted(RangePointResult),
    ManualQueryReply {
        request_id: u64,
        target: String,
        query: String,
        reply: Result<String, String>,
    },
    CalibratorBackupSaved {
        path: PathBuf,
        manifest: CalibratorBackupManifest,
        active_vs_prev_diff: VaultComparison,
        active_vs_default_diff: VaultComparison,
    },
    MeterBackupSaved {
        json_path: PathBuf,
        nvram_bin_path: Option<PathBuf>,
        backup: Meter3458ABackup,
    },
    GenericDmmBackupSaved {
        json_path: PathBuf,
        backup: crate::GenericDmmBackup,
    },
    VaultDiffReady(VaultComparison),
    ReportGenerated {
        path: PathBuf,
        additional_paths: Vec<PathBuf>,
    },
    ExportCompleted {
        csv_path: PathBuf,
        json_path: PathBuf,
    },
    CampaignFinished {
        aborted: bool,
        summary: String,
    },
    Cal72SessionLoaded {
        config: Option<Cal72MonitorConfig>,
        active: bool,
        next_due_utc: Option<DateTime<Utc>>,
        slot_data: Vec<(String, PathBuf, Vec<Cal72Sample>, Cal72SlotAnalysis)>,
    },
    Cal72SlotUpdated {
        slot_id: String,
        csv_path: PathBuf,
        samples: Vec<Cal72Sample>,
        analysis: Cal72SlotAnalysis,
    },
    Cal72Status {
        active: bool,
        polling_now: bool,
        status_text: String,
        last_cycle_utc: Option<DateTime<Utc>>,
        next_due_utc: Option<DateTime<Utc>>,
    },
    CalCheckCompleted(CalCheckSummary),
    SelfTestCompleted {
        status_code: i32,
        faults: Vec<(u16, String)>,
    },
    LinearityPointCompleted(LinearityPointRecord),
    LinearitySweepCompleted {
        records: Vec<LinearityPointRecord>,
        aborted: bool,
    },
    AcFlatnessPointCompleted(AcFlatnessPointRecord),
    AcFlatnessSweepCompleted {
        records: Vec<AcFlatnessPointRecord>,
        aborted: bool,
    },
    Error {
        context: String,
        message: String,
    },
    Meter5790AState(pandora_instruments::Fluke5790ALiveState),
    Datron1271State(pandora_instruments::Datron1271LiveState),
    Datron1281State(pandora_instruments::Datron1281LiveState),
    /// Result of a standalone Datron 1281 Selfcal (`*CAL?`) or `SELFCORR` command.
    Datron1281SelfcalCompleted {
        passed: bool,
        message: String,
    },
    /// Live telemetry snapshot of the MIL 6010B DCC Resistance Bridge.
    Mil6010bState(pandora_instruments::Mil6010bLiveState),
    /// One acquired measurement sample from the MIL 6010B DCC Resistance Bridge.
    Mil6010bSample(pandora_instruments::Mil6010bReading),
    /// Completion notice for a MIL 6010B DCC Bridge measurement run.
    Mil6010bRunFinished {
        sample_count: usize,
        message: String,
    },
    Datron4950State(pandora_instruments::Datron4950LiveState),
    Fluke8508aState(pandora_instruments::Fluke8508aLiveState),
    Keithley2001State(pandora_instruments::Keithley2001LiveState),
    Keithley2002State(pandora_instruments::Keithley2002LiveState),
    Hp34420aState(pandora_instruments::Hp34420aLiveState),
    Keithley182State(pandora_instruments::Keithley182LiveState),
    Keithley2182State(pandora_instruments::Keithley2182LiveState),
    SiglentSdm3065xState(pandora_instruments::SiglentSdm3065xLiveState),
    CampaignAborted {
        reason: String,
        auto_bundle_path: Option<PathBuf>,
    },
    /// A file the engine writes for the operator (record journal, automatic diagnostics bundle)
    /// could not be written (`message` is `Some`), or is being written again (`None`). `source`
    /// names the file kind and keys the standing fault flag the header shows.
    StorageFault {
        source: String,
        message: Option<String>,
    },
    GpibScanProgress {
        current_pad: u8,
        end_pad: u8,
        latest_hit: Option<pandora_instruments::GpibScanHit>,
    },
    GpibScanCompleted {
        hits: Vec<pandora_instruments::GpibScanHit>,
        error: Option<String>,
    },
    PrecheckCompleted {
        ok: bool,
        summary_lines: Vec<String>,
    },
    InstrumentStateUnknown {
        target: String,
        reason: String,
    },
    PausedStateChanged {
        paused: bool,
    },
    /// Emitted when Reset All has aborted all active workers, issued dialect-specific
    /// Standby/Clear/Reset on connected hardware, and returned the engine to Start/Idle.
    ResetAllCompleted {
        summary: String,
    },
    ServiceOperationProgress {
        operation: String,
        elapsed_secs: u64,
        estimated_total_secs: u64,
        active: bool,
    },
    BusInterfacesCleared {
        count: usize,
        summary: String,
    },
    Detector5790AFault {
        message: String,
    },
    Fluke5790ASelfTestDone(Result<pandora_instruments::Fluke5790ASelfTestResult, String>),
    ServiceScheduleStatus(crate::service_scheduler::ServiceScheduleStatus),
    DmmSelfTestDone {
        dmm_label: String,
        passed: bool,
        summary: String,
    },
    Fluke5790ACalReportDone(Result<pandora_instruments::Fluke5790ACalReport, String>),
    Fluke5790ADcZeroDone(Result<pandora_instruments::Fluke5790ADcZeroResult, String>),
    Fluke5450aState(pandora_instruments::Fluke5450aLiveState),
    Fluke5450aTwoWireEnhancementDone(
        Result<pandora_instruments::Fluke5450aTwoWireEnhancementResult, String>,
    ),
    Fluke5450aSpcalAdjustDone(Result<pandora_instruments::Fluke5450aSpcalStepResult, String>),
    /// Measured actual resistance `(nominal_ohms, measured_ohms, ref_label)` from 3458A or DCC Bridge for 5450A SPCAL.
    Fluke5450aReferenceMeasured(Result<(f64, f64, String), String>),
    /// Emitted globally when an OS network error interrupts an active hardware operation.
    /// The engine pauses and awaits [`NetworkRecoveryAction`] instead of aborting.
    NetworkConnectionLost {
        context: String,
        error: String,
    },
    /// Emitted once a global network recovery action (`ReconnectAndResume`, `ResetEverything`,
    /// or `AbortOperations`) completes.
    NetworkRecoveryResolved {
        action: NetworkRecoveryAction,
        message: String,
    },
}

/// Shared synchronization slot for blocking an active engine worker on the global
/// "Network connection lost" recovery modal.
pub type NetworkRecoverySlot = std::sync::Arc<(
    std::sync::Mutex<Option<NetworkRecoveryAction>>,
    std::sync::Condvar,
)>;

/// Asynchronous handle linking `pandora-gui` (or headless test harnesses) to the background engine thread.
#[derive(Clone)]
pub struct EngineChannels {
    pub cmd_tx: crossbeam_channel::Sender<EngineCommand>,
    pub event_rx: crossbeam_channel::Receiver<EngineEvent>,
    pub emergency_stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub paused: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub network_recovery: NetworkRecoverySlot,
}

impl EngineChannels {
    /// Blocking receive with timeout; returns `Ok(Some(ev))` on event, `Ok(None)` on timeout,
    /// or `Err` when the engine event channel has disconnected.
    pub fn recv_event_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Option<EngineEvent>, &'static str> {
        match self.event_rx.recv_timeout(timeout) {
            Ok(ev) => Ok(Some(ev)),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => Ok(None),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                Err("engine event channel disconnected")
            }
        }
    }
    /// Creates an in-memory inert loopback pair (useful for UI `--smoke` rendering tests).
    pub fn dummy() -> (
        Self,
        crossbeam_channel::Receiver<EngineCommand>,
        crossbeam_channel::Sender<EngineEvent>,
    ) {
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (ev_tx, event_rx) = crossbeam_channel::unbounded();
        let emergency_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        (
            Self {
                cmd_tx,
                event_rx,
                emergency_stop,
                paused: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                network_recovery: std::sync::Arc::new((
                    std::sync::Mutex::new(None),
                    std::sync::Condvar::new(),
                )),
            },
            cmd_rx,
            ev_tx,
        )
    }

    /// Triggers the atomic emergency stop flag AND enqueues `EngineCommand::EmergencyStandby`.
    pub fn trigger_emergency_standby(&self) {
        self.emergency_stop
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.paused
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = self.cmd_tx.send(EngineCommand::EmergencyStandby);
    }

    /// Updates the atomic pause flag AND notifies the engine router (`EngineCommand::SetPaused`).
    pub fn set_paused(&self, paused: bool) {
        self.paused
            .store(paused, std::sync::atomic::Ordering::SeqCst);
        let _ = self.cmd_tx.send(EngineCommand::SetPaused { paused });
    }

    /// Delivers the operator's choice from the global "Network connection lost" modal to any
    /// paused worker thread AND enqueues `EngineCommand::ResolveNetworkRecovery` for idle/async ops.
    pub fn resolve_network_recovery(&self, action: NetworkRecoveryAction) {
        if action == NetworkRecoveryAction::AbortOperations {
            self.emergency_stop
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.paused
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        let (lock, cvar) = &*self.network_recovery;
        if let Ok(mut guard) = lock.lock() {
            *guard = Some(action);
            cvar.notify_all();
        }
        let _ = self
            .cmd_tx
            .send(EngineCommand::ResolveNetworkRecovery { action });
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Success,
    Warn,
    Error,
}

/// Convenient helper describing a `CalFunction` label.
pub fn function_code_str(func: CalFunction) -> &'static str {
    match func {
        CalFunction::DcVolts => "DCV",
        CalFunction::AcVolts => "ACV",
        CalFunction::DcCurrent => "DCI",
        CalFunction::AcCurrent => "ACI",
        CalFunction::Resistance2W | CalFunction::Resistance4W => "OHM",
        CalFunction::WidebandAc => "WB",
    }
}

/// Model display name helper.
pub fn model_display_str(model: CalibratorModel) -> &'static str {
    match model {
        CalibratorModel::Fluke5700A => "Fluke 5700A",
        CalibratorModel::Fluke5700Aep => "Fluke 5700A/EP",
        CalibratorModel::Fluke5720A => "Fluke 5720A",
        CalibratorModel::Fluke5730A => "Fluke 5730A",
        CalibratorModel::Datron4808 => "Datron 4808",
        CalibratorModel::Datron4708 => "Datron 4708",
        CalibratorModel::Datron4200A => "Datron 4200A",
        CalibratorModel::Fluke5440B => "Fluke 5440A/B",
        CalibratorModel::Fluke5450A => "Fluke 5450A",
    }
}

/// Builds the complete editable test point table for a Datron 4708 / 4808 calibrator and selected
/// [`VerificationPointProfile`] (`ServiceManual` Section 7 Cardinal vs `Dmm3458AAligned` `0/10%/50%/100%/190%`).
pub fn default_editable_points_for_datron_profile(
    model: pandora_instruments::DatronModel,
    interval: crate::datron_specs::DatronSpecInterval,
    profile: VerificationPointProfile,
    allow_extended_5790a: bool,
) -> Vec<EditableTestPoint> {
    if profile == VerificationPointProfile::Fluke5790AAcv {
        let fam = match model {
            pandora_instruments::DatronModel::Datron4708 => CalibratorFamily::Datron4708,
            pandora_instruments::DatronModel::Datron4808 => CalibratorFamily::Datron4808,
            pandora_instruments::DatronModel::Datron4200A => CalibratorFamily::Datron4200A,
        };
        let mut out = fluke_5790a_alternate_acv_points(fam, false, true);
        out.extend(fluke_5790a_granular_aci_points(true));
        return insert_required_protocol_gates(out);
    }
    let opts = model.default_options();
    let table = crate::datron_specs::generate_datron_verification_table_for_profile(
        model,
        interval,
        profile,
        &opts,
        pandora_instruments::datron4708::DatronResistanceRangeBase::R2ToR9,
        allow_extended_5790a,
    );
    insert_required_protocol_gates(
        table
            .into_iter()
            .map(|p| EditableTestPoint {
                enabled: true,
                function: p.suite_code,
                range_token: format!("R{}", p.range_code),
                value: p.nominal_value,
                unit: p.unit.to_string(),
                freq_hz: p.frequency_hz.unwrap_or(0.0),
                range_lock_from: None,
                custom_ref_uncert_ppm: None,
                dmm_range_override: p.dmm_range_override,
                samples_override: None,
                reject_override: None,
                nplc_override: None,
                aper_override: None,
                soak_delay_secs: None,
                detector_override: PointDetectorChoice::Auto,
                max_retries: default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: SenseModeChoice::Auto,
                mil6010b_override: None,
                source_footprint_id: None,
                zero_null_action: Default::default(),
            })
            .collect(),
    )
}

/// Maps an IAL calibrator `driver_id` to its [`CalibratorFamily`].
pub fn calibrator_family_for_driver_id(driver_id: &str) -> Option<CalibratorFamily> {
    match driver_id.trim().to_ascii_lowercase().as_str() {
        "fluke_5700a" => Some(CalibratorFamily::Fluke5700A),
        "fluke_5700a_ep" | "fluke_5700aep" => Some(CalibratorFamily::Fluke5700Aep),
        "fluke_5720a" => Some(CalibratorFamily::Fluke5720A),
        "fluke_5730a" => Some(CalibratorFamily::Fluke5730A),
        "fluke_5440b" | "fluke_5440a" => Some(CalibratorFamily::Fluke5440B),
        "fluke_5450a" => Some(CalibratorFamily::Fluke5450A),
        "datron_4708" => Some(CalibratorFamily::Datron4708),
        "datron_4808" => Some(CalibratorFamily::Datron4808),
        "datron_4200a" => Some(CalibratorFamily::Datron4200A),
        _ => None,
    }
}

/// Maps a [`CalibratorFamily`] back to its canonical IAL `driver_id`.
pub fn driver_id_for_calibrator_family(family: CalibratorFamily) -> &'static str {
    match family {
        CalibratorFamily::Fluke5700A => "fluke_5700a",
        CalibratorFamily::Fluke5700Aep => "fluke_5700aep",
        CalibratorFamily::Fluke5720A => "fluke_5720a",
        CalibratorFamily::Fluke5730A => "fluke_5730a",
        CalibratorFamily::Fluke5440B => "fluke_5440b",
        CalibratorFamily::Fluke5450A => "fluke_5450a",
        CalibratorFamily::Datron4708 => "datron_4708",
        CalibratorFamily::Datron4808 => "datron_4808",
        CalibratorFamily::Datron4200A => "datron_4200a",
    }
}

/// Returns the resistance cardinal output choices `(token, label, nominal_ohms)` supported by
/// an IAL resistance-sourcing calibrator driver within the MIL 6010B DCC bridge range (1 Ω .. 100 kΩ).
pub fn dcc_cardinal_choices_for_driver(
    driver_id: &str,
) -> &'static [(&'static str, &'static str, f64)] {
    match driver_id.trim().to_ascii_lowercase().as_str() {
        "datron_4708" | "datron_4808" => &[
            ("R2", "10 Ω (R2)", 10.0),
            ("R3", "100 Ω (R3)", 100.0),
            ("R4", "1 kΩ (R4)", 1_000.0),
            ("R5", "10 kΩ (R5)", 10_000.0),
            ("R6", "100 kΩ (R6)", 100_000.0),
        ],
        _ => &[
            ("OHM1", "1 Ω", 1.0),
            ("OHM1.9", "1.9 Ω", 1.9),
            ("OHM10", "10 Ω", 10.0),
            ("OHM19", "19 Ω", 19.0),
            ("OHM100", "100 Ω", 100.0),
            ("OHM190", "190 Ω", 190.0),
            ("OHM1K", "1 kΩ", 1_000.0),
            ("OHM1.9K", "1.9 kΩ", 1_900.0),
            ("OHM10K", "10 kΩ", 10_000.0),
            ("OHM19K", "19 kΩ", 19_000.0),
            ("OHM100K", "100 kΩ", 100_000.0),
        ],
    }
}

/// Resolves a cardinal source token (e.g. `"OHM10"` or `"R3"`) to its nominal resistance in Ohms.
pub fn dcc_cardinal_value_for_token(driver_id: &str, token: &str) -> Option<f64> {
    let tok_up = token.trim().to_ascii_uppercase();
    dcc_cardinal_choices_for_driver(driver_id)
        .iter()
        .find(|(t, _, _)| t.eq_ignore_ascii_case(&tok_up))
        .map(|(_, _, v)| *v)
}

/// Finds the nearest supported resistance cardinal `(token, label, nominal_ohms)` for `driver_id`.
pub fn dcc_nearest_cardinal_for_driver(
    driver_id: &str,
    ohms: f64,
) -> (&'static str, &'static str, f64) {
    let choices = dcc_cardinal_choices_for_driver(driver_id);
    if !ohms.is_finite() || ohms <= 0.0 {
        return choices[0];
    }
    choices
        .iter()
        .copied()
        .min_by(|a, b| {
            let da = (a.2.ln() - ohms.ln()).abs();
            let db = (b.2.ln() - ohms.ln()).abs();
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(choices[0])
}

/// Builds the default `OHM-DCC` (Alternate 4-Wire Resistance via MIL 6010B DCC Bridge)
/// calibration test points covering `1 Ω ..= 19 kΩ` without short (`0 Ω`).
pub fn default_editable_points_for_ohm_dcc(is_datron: bool) -> Vec<EditableTestPoint> {
    let items: &[(&str, f64)] = if is_datron {
        &[
            ("R2", 10.0),
            ("R3", 100.0),
            ("R4", 1_000.0),
            ("R5", 10_000.0),
        ]
    } else {
        &[
            ("OHM1", 1.0),
            ("OHM1.9", 1.9),
            ("OHM10", 10.0),
            ("OHM19", 19.0),
            ("OHM100", 100.0),
            ("OHM190", 190.0),
            ("OHM1K", 1_000.0),
            ("OHM1.9K", 1_900.0),
            ("OHM10K", 10_000.0),
            ("OHM19K", 19_000.0),
        ]
    };
    items
        .iter()
        .map(|&(range_token, value)| {
            // Pick a sensible Rs decade within MIL 6010B 1:14 ratio and safe test current Ix.
            let rs_ohms = if value <= 10.0 {
                10.0
            } else if value <= 100.0 {
                100.0
            } else if value <= 1_000.0 {
                1_000.0
            } else {
                10_000.0
            };
            let ix_ma = if value <= 10.0 {
                10.0
            } else if value <= 100.0 {
                5.0
            } else if value <= 1_000.0 {
                1.0
            } else {
                0.3
            };
            EditableTestPoint {
                enabled: true,
                function: "OHM-DCC".to_string(),
                range_token: range_token.to_string(),
                value,
                unit: "OHM".to_string(),
                freq_hz: 0.0,
                range_lock_from: None,
                custom_ref_uncert_ppm: None,
                dmm_range_override: None,
                samples_override: None,
                reject_override: None,
                nplc_override: None,
                aper_override: None,
                soak_delay_secs: None,
                detector_override: PointDetectorChoice::Mil6010bDcc,
                max_retries: default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: SenseModeChoice::FourWire,
                mil6010b_override: Some(pandora_instruments::Mil6010bConfig {
                    ix_ma,
                    rs_ohms,
                    rx_nominal_ohms: value,
                    rx_source_type: pandora_instruments::DccTerminalSourceType::DutCalibrator,
                    rx_source_token: range_token.to_string(),
                    rs_source_type: pandora_instruments::DccTerminalSourceType::FixedStandard,
                    ..Default::default()
                }),
                source_footprint_id: None,
                zero_null_action: Default::default(),
            }
        })
        .collect()
}

/// Appends default `OHM-DCC` (1 Ω .. 19 kΩ, no short) test points to `points` if none are present.
pub fn backfill_ohm_dcc_points(points: &mut Vec<EditableTestPoint>, is_datron: bool) {
    if !points
        .iter()
        .any(|p| p.function.eq_ignore_ascii_case("OHM-DCC"))
    {
        points.extend(default_editable_points_for_ohm_dcc(is_datron));
    }
}

/// Expands resistance zero-ohm (`0 Ω`) test points so every resistance function present in
/// `points` (`OHM` / `OHM4W` and `OHM2W` / `RES2W`) tests `0 Ω` on ALL available resistance
/// ranges of `dmm`, for any supported calibrator and DMM model.
pub fn expand_zero_ohm_points_for_dmm(
    points: Vec<EditableTestPoint>,
    dmm: PrimaryReferenceDmm,
) -> Vec<EditableTestPoint> {
    let data_pts: Vec<EditableTestPoint> =
        points.into_iter().filter(|p| !p.is_gate_row()).collect();
    if data_pts.is_empty() {
        return Vec::new();
    }

    let is_res_4w = |f: &str| {
        matches!(
            f.trim().to_ascii_uppercase().as_str(),
            "OHM" | "OHM4W" | "OHMF" | "RES4W" | "RES"
        )
    };
    let is_res_2w = |f: &str| matches!(f.trim().to_ascii_uppercase().as_str(), "OHM2W" | "RES2W");

    let mut out: Vec<EditableTestPoint> = Vec::with_capacity(data_pts.len() + 18);
    let mut emitted_4w = false;
    let mut emitted_2w = false;

    for pt in &data_pts {
        let is_4w = is_res_4w(&pt.function);
        let is_2w = is_res_2w(&pt.function);
        if is_4w || is_2w {
            let already = if is_4w { emitted_4w } else { emitted_2w };
            if !already {
                if is_4w {
                    emitted_4w = true;
                } else {
                    emitted_2w = true;
                }
                let cal_func = if is_4w {
                    pandora_instruments::CalFunction::Resistance4W
                } else {
                    pandora_instruments::CalFunction::Resistance2W
                };
                // Pick the first existing zero point for this function as template, or synthesize from `pt`.
                let template = data_pts
                    .iter()
                    .find(|p| {
                        (if is_4w {
                            is_res_4w(&p.function)
                        } else {
                            is_res_2w(&p.function)
                        }) && p.value.abs() < 1e-12
                    })
                    .cloned()
                    .unwrap_or_else(|| {
                        let mut t = pt.clone();
                        t.value = 0.0;
                        t.freq_hz = 0.0;
                        t.range_lock_from = None;
                        if !t.range_token.starts_with('R') {
                            t.range_token = "OHM0".to_string();
                        }
                        t
                    });
                let ranges = crate::primary_dmm::dmm_ranges_for_function(dmm, cal_func);
                for (range_si, _) in ranges {
                    let mut zp = template.clone();
                    zp.value = 0.0;
                    zp.freq_hz = 0.0;
                    zp.dmm_range_override = Some(range_si);
                    out.push(zp);
                }
            }
            // Skip original zero points (they were replaced by the full range expansion above).
            if pt.value.abs() < 1e-12 {
                continue;
            }
        }
        out.push(pt.clone());
    }

    insert_required_protocol_gates(out)
}

/// Applies the optimal fixed Reference DMM range (minimizing combined total uncertainty while
/// keeping every point's calibrator source scale intact) and clamps per-point NPLC overrides
/// to the valid bounds of `dmm`.
pub fn apply_optimal_dmm_ranges_to_points(
    points: &mut [EditableTestPoint],
    dmm: PrimaryReferenceDmm,
) {
    let nplc_bounds = crate::primary_dmm::dmm_nplc_bounds(dmm);
    for pt in points.iter_mut() {
        if pt.is_gate_row() {
            continue;
        }
        let fn_up = pt.function.trim().to_ascii_uppercase();
        let cal_func = match fn_up.as_str() {
            "ACV" => pandora_instruments::CalFunction::AcVolts,
            "WBV" => pandora_instruments::CalFunction::WidebandAc,
            "DCI" => pandora_instruments::CalFunction::DcCurrent,
            "ACI" => pandora_instruments::CalFunction::AcCurrent,
            "OHM2W" | "RES2W" => pandora_instruments::CalFunction::Resistance2W,
            "OHM" | "OHM4W" | "RES" => pandora_instruments::CalFunction::Resistance4W,
            _ => pandora_instruments::CalFunction::DcVolts,
        };
        let is_zero_ohm = matches!(
            cal_func,
            pandora_instruments::CalFunction::Resistance4W
                | pandora_instruments::CalFunction::Resistance2W
        ) && pt.value.abs() < 1e-12;
        if is_zero_ohm {
            // Preserve explicit per-range zero-ohm DMM range overrides that belong to `dmm`.
            let valid_ranges = crate::primary_dmm::dmm_ranges_for_function(dmm, cal_func);
            let keep_override = pt.dmm_range_override.is_some_and(|ov| {
                valid_ranges
                    .iter()
                    .any(|(r, _)| *r > 0.0 && ((ov - r).abs() / r) < 0.02)
            });
            if !keep_override {
                pt.dmm_range_override = valid_ranges.first().map(|(r, _)| *r);
            }
        } else {
            let freq_opt = (pt.freq_hz.is_finite() && pt.freq_hz > 0.0).then_some(pt.freq_hz);
            pt.dmm_range_override =
                crate::primary_dmm::optimal_dmm_range_for_point(dmm, cal_func, pt.value, freq_opt);
        }
        if let Some(ref mut n) = pt.nplc_override {
            if let Some((lo, hi, _)) = nplc_bounds {
                *n = n.clamp(lo, hi);
            } else {
                pt.nplc_override = None;
            }
        }
    }
}

/// Builds the default Fluke 5440A/B DCV-only verification table across all 6 published ranges:
/// `0–220 mV` & `0.22–2.2 V` (divider/low-V), `0–11 V`, `11–22 V`, `22–275 V`, and `275–1100 V`.
pub fn default_editable_points_for_fluke5440b(_interval: CalInterval) -> Vec<EditableTestPoint> {
    const POINTS: &[(&str, f64, f64)] = &[
        ("220mV", 0.0, 3.0),
        ("220mV", 0.1, 3.0),
        ("220mV", -0.1, 3.0),
        ("220mV", 0.2, 3.0),
        ("220mV", -0.2, 3.0),
        ("2.2V", 1.0, 3.0),
        ("2.2V", -1.0, 3.0),
        ("2.2V", 2.0, 3.0),
        ("2.2V", -2.0, 3.0),
        ("11V", 5.0, 4.0),
        ("11V", -5.0, 4.0),
        ("11V", 10.0, 5.0),
        ("11V", -10.0, 5.0),
        ("22V", 15.0, 5.0),
        ("22V", -15.0, 5.0),
        ("22V", 20.0, 5.0),
        ("22V", -20.0, 5.0),
        ("275V", 100.0, 8.0),
        ("275V", -100.0, 8.0),
        ("275V", 200.0, 8.0),
        ("275V", -200.0, 8.0),
        ("1100V", 500.0, 10.0),
        ("1100V", -500.0, 10.0),
        ("1100V", 1000.0, 12.0),
        ("1100V", -1000.0, 12.0),
    ];
    POINTS
        .iter()
        .map(|&(rng, val, soak)| EditableTestPoint {
            enabled: true,
            function: "DCV".to_string(),
            range_token: rng.to_string(),
            value: val,
            unit: "V".to_string(),
            freq_hz: 0.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: if val.abs() < 1e-12 { Some(10.0) } else { None },
            samples_override: None,
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: Some(soak),
            detector_override: PointDetectorChoice::Auto,
            max_retries: 2,
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: SenseModeChoice::TwoWire,
            mil6010b_override: None,
            source_footprint_id: None,
            zero_null_action: Default::default(),
        })
        .collect()
}

/// Builds the complete Fluke 5450A resistance-only verification table (`SHORT` + all 17 cardinal
/// resistances `1 Ω .. 100 MΩ`, excluding 190 MΩ) with published accuracy specifications.
pub fn default_editable_points_for_fluke5450a(
    _interval: CalInterval,
    two_wire: bool,
) -> Vec<EditableTestPoint> {
    let mut out = Vec::with_capacity(18);
    for spec in &pandora_instruments::FLUKE_5450A_SPECS {
        let is_high_r = spec.nominal_ohms >= 10.0e6;
        let row_fn = if two_wire || spec.nominal_ohms >= 100.0e6 {
            "OHM2W"
        } else {
            "OHM"
        };
        let pt = EditableTestPoint {
            enabled: true,
            function: row_fn.to_string(),
            range_token: spec.label.to_string(),
            value: spec.nominal_ohms,
            unit: "OHM".to_string(),
            freq_hz: 0.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: if spec.nominal_ohms <= 0.0 {
                Some(10.0)
            } else {
                None
            },
            samples_override: None,
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: Some(if is_high_r { 10.0 } else { 4.0 }),
            detector_override: PointDetectorChoice::Auto,
            max_retries: 2,
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: if row_fn == "OHM2W" {
                SenseModeChoice::TwoWire
            } else {
                SenseModeChoice::FourWire
            },
            mil6010b_override: None,
            source_footprint_id: None,
            zero_null_action: Default::default(),
        };
        out.push(pt);
    }
    out
}

pub fn default_editable_points_for_datron(
    model: pandora_instruments::DatronModel,
    interval: crate::datron_specs::DatronSpecInterval,
    allow_extended_5790a: bool,
) -> Vec<EditableTestPoint> {
    default_editable_points_for_datron_profile(
        model,
        interval,
        VerificationPointProfile::ServiceManual,
        allow_extended_5790a,
    )
}

/// Canonical 27-frequency grid (`10 Hz .. 1 MHz`) for the Fluke 5790A ACV verification matrix.
pub const F5790_ACV_FREQS: [f64; 27] = [
    10.0, 15.0, 20.0, 40.0, 50.0, 60.0, 100.0, 200.0, 400.0, 1e3, 2e3, 3e3, 4e3, 5e3, 6.25e3, 8e3,
    10e3, 15e3, 20e3, 30e3, 50e3, 100e3, 200e3, 300e3, 500e3, 700e3, 1e6,
];

/// Canonical 46-entry ACV amplitude sequence (`1 mV .. 1000 V`) paired 1:1 with [`F5790_ACV_RANGES`].
pub const F5790_ACV_AMPS: [f64; 46] = [
    1e-3, 2e-3, 2e-3, 6e-3, 6e-3, 10e-3, 19e-3, 20e-3, 20e-3, 30e-3, 60e-3, 60e-3, 100e-3, 190e-3,
    200e-3, 210e-3, 210e-3, 300e-3, 600e-3, 600e-3, 1.00, 2.0, 2.1, 2.1, 3.0, 6.0, 6.0, 10.00,
    20.0, 21.0, 21.000, 30.0, 60.0, 60.0, 100.0, 190.0, 200.0, 210.0, 210.0, 300.0, 400.0, 600.0,
    600.0, 700.0, 750.0, 1000.00,
];

/// Canonical 46-entry locked Fluke 5790A voltage range sequence (`2.2 mV .. 1000 V`) paired 1:1 with [`F5790_ACV_AMPS`].
pub const F5790_ACV_RANGES: [f64; 46] = [
    2.2e-3, 2.2e-3, 7e-3, 7e-3, 22e-3, 22e-3, 22e-3, 22e-3, 70e-3, 70e-3, 70e-3, 220e-3, 220e-3,
    220e-3, 220e-3, 220e-3, 700e-3, 700e-3, 700e-3, 2.2, 2.2, 2.2, 2.2, 7.0, 7.0, 7.0, 22.0, 22.00,
    22.0, 22.0, 70.00, 70.00, 70.0, 220.0, 220.0, 220.0, 220.0, 220.0, 700.0, 700.0, 700.0, 700.0,
    1000.0, 1000.0, 1000.0, 1000.00,
];

/// Canonical 25-frequency grid for the Datron 4708/4808 `R3 2 mV @ 7 mV` 5790A ACV sub-group
/// (omits `300 kHz` and `700 kHz` from [`F5790_ACV_FREQS`]).
const DATRON_5790_R3_2MV_7MV_FREQS: [f64; 25] = [
    10.0, 15.0, 20.0, 40.0, 50.0, 60.0, 100.0, 200.0, 400.0, 1e3, 2e3, 3e3, 4e3, 5e3, 6.25e3, 8e3,
    10e3, 15e3, 20e3, 30e3, 50e3, 100e3, 200e3, 500e3, 1e6,
];

/// Generates the Datron 4708 / 4808 + Fluke 5790A alternate ACV verification protocol
/// (`1069` points spanning `R2` `1 mV` through `R8` `1000 V`, `10 Hz .. 1 MHz`, locked 5790A
/// ranges `2.2 mV .. 1000 V`, 2-wire `S0=` local sense).
pub fn datron_5790a_acv_points() -> Vec<EditableTestPoint> {
    let freqs_all: &[f64] = &F5790_ACV_FREQS; // 27 freqs: 10 Hz .. 1 MHz
    let freqs_r3_2mv_7mv: &[f64] = &DATRON_5790_R3_2MV_7MV_FREQS; // 25 freqs
    let freqs_10_to_100k: &[f64] = &F5790_ACV_FREQS[..22]; // 22 freqs: 10 Hz .. 100 kHz
    let freqs_10_to_30k: &[f64] = &F5790_ACV_FREQS[..20]; // 20 freqs: 10 Hz .. 30 kHz
    let freqs_20_to_30k: &[f64] = &F5790_ACV_FREQS[2..20]; // 18 freqs: 20 Hz .. 30 kHz
    let freqs_40_to_30k: &[f64] = &F5790_ACV_FREQS[3..20]; // 17 freqs: 40 Hz .. 30 kHz

    // (cal_range, value_v, meter_5790a_range_v, freqs_hz)
    let groups: &[(&str, f64, f64, &[f64])] = &[
        ("R2", 0.001, 0.0022, freqs_all),
        ("R3", 0.002, 0.0022, freqs_all),
        ("R3", 0.002, 0.007, freqs_r3_2mv_7mv),
        ("R3", 0.006, 0.007, freqs_10_to_100k),
        ("R3", 0.01, 0.022, freqs_all),
        ("R3", 0.019, 0.022, freqs_all),
        ("R4", 0.02, 0.022, freqs_all),
        ("R4", 0.02, 0.07, freqs_all),
        ("R4", 0.03, 0.07, freqs_all),
        ("R4", 0.06, 0.07, freqs_all),
        ("R4", 0.06, 0.22, freqs_all),
        ("R4", 0.1, 0.22, freqs_all),
        ("R4", 0.19, 0.22, freqs_all),
        ("R5", 0.2, 0.22, freqs_all),
        ("R5", 0.21, 0.22, freqs_all),
        ("R5", 0.21, 0.7, freqs_all),
        ("R5", 0.3, 0.7, freqs_all),
        ("R5", 0.6, 0.7, freqs_all),
        ("R5", 0.6, 2.2, freqs_all),
        ("R5", 1.0, 2.2, freqs_all),
        ("R5", 1.9, 2.2, freqs_all),
        ("R6", 2.1, 2.2, freqs_all),
        ("R6", 2.1, 7.0, freqs_all),
        ("R6", 3.0, 7.0, freqs_all),
        ("R6", 6.0, 7.0, freqs_all),
        ("R6", 6.0, 22.0, freqs_all),
        ("R6", 10.0, 22.0, freqs_all),
        ("R6", 19.0, 22.0, freqs_all),
        ("R7", 21.0, 22.0, freqs_all),
        ("R7", 21.0, 70.0, freqs_10_to_100k),
        ("R7", 30.0, 70.0, freqs_10_to_100k),
        ("R7", 60.0, 70.0, freqs_10_to_100k),
        ("R7", 60.0, 220.0, freqs_10_to_100k),
        ("R7", 100.0, 220.0, freqs_10_to_100k),
        ("R7", 190.0, 220.0, freqs_10_to_100k),
        ("R8", 200.0, 220.0, freqs_10_to_30k),
        ("R8", 210.0, 220.0, freqs_10_to_30k),
        ("R8", 210.0, 700.0, freqs_20_to_30k),
        ("R8", 300.0, 700.0, freqs_20_to_30k),
        ("R8", 600.0, 700.0, freqs_40_to_30k),
        ("R8", 600.0, 1000.0, freqs_40_to_30k),
        ("R8", 700.0, 1000.0, freqs_40_to_30k),
        ("R8", 750.0, 1000.0, freqs_40_to_30k),
        ("R8", 1000.0, 1000.0, freqs_40_to_30k),
    ];

    let mut out = Vec::with_capacity(1069);
    for &(range_token, amp, rng5790, freqs) in groups {
        for &freq in freqs {
            out.push(EditableTestPoint {
                enabled: true,
                function: "ACV".to_string(),
                range_token: range_token.to_string(),
                value: amp,
                unit: "V".to_string(),
                freq_hz: freq,
                range_lock_from: None,
                custom_ref_uncert_ppm: None,
                dmm_range_override: Some(rng5790),
                samples_override: None,
                reject_override: None,
                nplc_override: None,
                aper_override: None,
                soak_delay_secs: None,
                detector_override: PointDetectorChoice::Fluke5790A,
                max_retries: default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: SenseModeChoice::Auto,
                mil6010b_override: None,
                source_footprint_id: None,
                zero_null_action: Default::default(),
            });
        }
    }
    out
}

/// Generates the specification-validated Fluke 5790A ACV test matrix.
/// For Datron 4708 / 4808, returns the canonical 1069-point envelope-verified protocol
/// ([`datron_5790a_acv_points`]); for Fluke 57xx, filters every `(amplitude, locked_5790a_range,
/// frequency)` tuple against both the Fluke 5790A and 57xx/5725A specification envelopes.
pub fn fluke_5790a_alternate_acv_points(
    family: CalibratorFamily,
    has_5725a: bool,
    _use_input1: bool,
) -> Vec<EditableTestPoint> {
    if family.is_datron() {
        return datron_5790a_acv_points();
    }
    let mut out = Vec::with_capacity(720);
    for i in 0..F5790_ACV_AMPS.len() {
        let amp = F5790_ACV_AMPS[i];
        let rng5790 = F5790_ACV_RANGES[i];
        let range_token = if family.is_fluke() {
            if amp <= 0.0022 {
                "AC2_2MV"
            } else if amp <= 0.022 {
                "AC22MV"
            } else if amp <= 0.220 {
                "AC220MV"
            } else if amp <= 2.2 {
                "AC2_2V"
            } else if amp <= 22.0 {
                "AC22V"
            } else if amp <= 220.0 {
                "AC220V"
            } else {
                "AC1100V"
            }
        } else if amp < 0.020 {
            "R3"
        } else if amp < 0.200 {
            "R4"
        } else if amp < 2.0 {
            "R5"
        } else if amp < 20.0 {
            "R6"
        } else if amp < 200.0 {
            "R7"
        } else {
            "R8"
        };

        for &freq in &F5790_ACV_FREQS {
            // 1) Fluke 5790A spec envelope check (Fluke 5790A Specifications pp. 3-10)
            if amp > rng5790 * 1.001 || (amp * freq) > 1.0e8 {
                continue;
            }
            let max_5790_freq = if rng5790 >= 700.0 {
                100_000.0
            } else if rng5790 >= 220.0 {
                500_000.0
            } else {
                1_000_000.0
            };
            if !(10.0..=max_5790_freq).contains(&freq) {
                continue;
            }

            // 2) Calibrator source spec envelope check
            let source_ok = if family.is_fluke() {
                if amp <= 22.0 {
                    (10.0..=1_000_000.0).contains(&freq)
                } else if amp <= 220.0 {
                    (10.0..=1_000_000.0).contains(&freq) && (amp * freq) <= 2.2e7
                } else if !has_5725a {
                    (amp <= 250.0 && (15.0..=1_000.0).contains(&freq))
                        || (amp <= 1100.0 && (50.0..=1_000.0).contains(&freq))
                } else {
                    (amp <= 1100.0 && (40.0..=30_000.0).contains(&freq))
                        || (amp <= 750.0 && (40.0..=100_000.0).contains(&freq))
                }
            } else if amp < 10e-3 {
                (10.0..=100_000.0).contains(&freq)
            } else if amp < 20.0 {
                (10.0..=1_000_000.0).contains(&freq)
            } else if amp < 200.0 {
                (10.0..=100_000.0).contains(&freq)
            } else {
                (10.0..=30_000.0).contains(&freq)
            };
            if !source_ok {
                continue;
            }

            out.push(EditableTestPoint {
                enabled: true,
                function: "ACV".to_string(),
                range_token: range_token.to_string(),
                value: amp,
                unit: "V".to_string(),
                freq_hz: freq,
                range_lock_from: None,
                custom_ref_uncert_ppm: None,
                dmm_range_override: Some(rng5790),
                samples_override: None,
                reject_override: None,
                nplc_override: None,
                aper_override: None,
                soak_delay_secs: None,
                detector_override: PointDetectorChoice::Fluke5790A,
                max_retries: default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: SenseModeChoice::Auto,
                mil6010b_override: None,
                source_footprint_id: None,
                zero_null_action: Default::default(),
            });
        }
    }
    out
}

/// Builds the complete editable protocol for [`VerificationPointProfile::Fluke5790AAcv`] (`"5790A ACV"`),
/// combining the 27×46 V-f-validated Fluke 5790A ACV matrix with 5790A ACI points.
pub fn default_editable_points_for_5790a_acv(
    family: CalibratorFamily,
    has_5725a: bool,
    use_input1: bool,
) -> Vec<EditableTestPoint> {
    let mut out = fluke_5790a_alternate_acv_points(family, has_5725a, use_input1);
    out.extend(fluke_5790a_granular_aci_points(family.is_datron()));
    out
}

/// Generates granular Fluke 5790A ACV verification points spanning all 13 Fluke 5790A voltage ranges
/// (`2.2 mV`, `7 mV`, `22 mV`, `70 mV`, `220 mV`, `700 mV`, `2.2 V`, `7 V`, `22 V`, `70 V`,
/// `220 V`, `700 V`, `1000 V`) and wide-band frequencies (`10 Hz .. 1 MHz`).
pub fn fluke_5790a_granular_acv_points(
    is_datron: bool,
    family: CalibratorFamily,
    has_5725a: bool,
) -> Vec<EditableTestPoint> {
    if is_datron || family.is_datron() {
        return datron_5790a_acv_points();
    }
    // (nominal_v, meter_5790a_range_v, fluke_tok, datron_tok, freqs_hz)
    let specs: &[(f64, f64, &str, &str, &[f64])] = &[
        (
            0.002,
            0.0022,
            "AC2_2MV",
            "R2",
            &[
                20.0,
                40.0,
                1_000.0,
                20_000.0,
                50_000.0,
                100_000.0,
                500_000.0,
                1_000_000.0,
            ],
        ),
        (
            0.006,
            0.007,
            "AC22MV",
            "R3",
            &[20.0, 40.0, 1_000.0, 20_000.0, 50_000.0, 100_000.0],
        ),
        (
            0.019,
            0.022,
            "AC22MV",
            "R3",
            &[
                10.0,
                20.0,
                40.0,
                1_000.0,
                20_000.0,
                50_000.0,
                100_000.0,
                500_000.0,
                1_000_000.0,
            ],
        ),
        (
            0.060,
            0.070,
            "AC220MV",
            "R4",
            &[20.0, 40.0, 1_000.0, 20_000.0, 50_000.0, 100_000.0],
        ),
        (
            0.190,
            0.220,
            "AC220MV",
            "R4",
            &[
                10.0,
                20.0,
                40.0,
                1_000.0,
                20_000.0,
                50_000.0,
                100_000.0,
                300_000.0,
                500_000.0,
                1_000_000.0,
            ],
        ),
        (
            0.600,
            0.700,
            "AC2_2V",
            "R5",
            &[20.0, 40.0, 1_000.0, 20_000.0, 50_000.0, 100_000.0],
        ),
        (
            1.900,
            2.2,
            "AC2_2V",
            "R5",
            &[
                10.0,
                20.0,
                40.0,
                1_000.0,
                20_000.0,
                50_000.0,
                100_000.0,
                300_000.0,
                500_000.0,
                1_000_000.0,
            ],
        ),
        (
            6.000,
            7.0,
            "AC22V",
            "R6",
            &[20.0, 40.0, 1_000.0, 20_000.0, 50_000.0, 100_000.0],
        ),
        (
            19.00,
            22.0,
            "AC22V",
            "R6",
            &[
                10.0,
                20.0,
                40.0,
                1_000.0,
                20_000.0,
                50_000.0,
                100_000.0,
                300_000.0,
                500_000.0,
                1_000_000.0,
            ],
        ),
        (
            60.00,
            70.0,
            "AC220V",
            "R7",
            &[20.0, 40.0, 1_000.0, 20_000.0, 50_000.0, 100_000.0],
        ),
        (
            190.0,
            220.0,
            "AC220V",
            "R7",
            &[10.0, 20.0, 40.0, 1_000.0, 20_000.0, 50_000.0, 100_000.0],
        ),
        (
            600.0,
            700.0,
            "AC1100V",
            "R8",
            &[40.0, 100.0, 1_000.0, 10_000.0, 20_000.0, 50_000.0],
        ),
        (
            1000.0,
            1000.0,
            "AC1100V",
            "R8",
            &[40.0, 100.0, 1_000.0, 10_000.0, 20_000.0, 30_000.0],
        ),
    ];

    let mut out = Vec::new();
    for &(volts, r5790, f_tok, d_tok, freqs) in specs {
        if is_datron && family == CalibratorFamily::Datron4708 && volts < 0.005 && d_tok == "R2" {
            // Datron 4708 ACV R2 (1 mV) supports up to 1.99999 mV, clamp 2 mV -> 1.9 mV on Datron
        }
        let adj_volts = if is_datron && d_tok == "R2" && volts > 0.0019 {
            0.0019
        } else {
            volts
        };
        let tok = if is_datron { d_tok } else { f_tok };
        for &f_hz in freqs {
            if !is_datron
                && family.is_fluke()
                && !has_5725a
                && fluke_point_requires_5725a("ACV", adj_volts, f_hz)
            {
                continue;
            }
            if is_datron && d_tok == "R3" && f_hz > 50_000.0 {
                continue;
            }
            if is_datron && d_tok == "R4" && f_hz > 100_000.0 {
                continue;
            }
            if is_datron && d_tok == "R5" && adj_volts > 1.0 && f_hz > 100_000.0 {
                continue;
            }
            if is_datron && d_tok == "R6" && adj_volts > 10.0 && f_hz > 100_000.0 {
                continue;
            }
            if is_datron && d_tok == "R8" && f_hz > 20_000.0 {
                continue;
            }
            out.push(EditableTestPoint {
                enabled: true,
                function: "ACV".to_string(),
                range_token: tok.to_string(),
                value: adj_volts,
                unit: "V".to_string(),
                freq_hz: f_hz,
                range_lock_from: None,
                custom_ref_uncert_ppm: None,
                dmm_range_override: Some(r5790),
                samples_override: None,
                reject_override: None,
                nplc_override: None,
                aper_override: None,
                soak_delay_secs: None,
                detector_override: PointDetectorChoice::Fluke5790A,
                max_retries: default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: SenseModeChoice::Auto,
                mil6010b_override: None,
                source_footprint_id: None,
                zero_null_action: Default::default(),
            });
        }
    }
    out
}

/// Generates granular Fluke 5790A + A40B Shunt ACI verification points across `100 µA .. 2 A`.
pub fn fluke_5790a_granular_aci_points(is_datron: bool) -> Vec<EditableTestPoint> {
    let specs: &[(f64, &str, &str, &[f64])] = &[
        (
            100.0e-6,
            "AC220UA",
            "R1",
            &[20.0, 40.0, 1_000.0, 5_000.0, 10_000.0],
        ),
        (
            1.0e-3,
            "AC2_2MA",
            "R2",
            &[20.0, 40.0, 1_000.0, 5_000.0, 10_000.0],
        ),
        (
            10.0e-3,
            "AC22MA",
            "R3",
            &[20.0, 40.0, 1_000.0, 5_000.0, 10_000.0],
        ),
        (
            100.0e-3,
            "AC220MA",
            "R4",
            &[20.0, 40.0, 1_000.0, 5_000.0, 10_000.0],
        ),
        (1.0, "AC2_2A", "R5", &[40.0, 1_000.0, 5_000.0, 10_000.0]),
        (2.0, "AC2_2A", "R5", &[40.0, 1_000.0, 5_000.0]),
    ];
    let mut out = Vec::new();
    for &(amps, f_tok, d_tok, freqs) in specs {
        let val = if !is_datron && amps < 0.5 {
            amps * 2.0
        } else if is_datron && amps > 1.9 {
            1.9
        } else {
            amps
        };
        let tok = if is_datron { d_tok } else { f_tok };
        for &f_hz in freqs {
            if is_datron && val > 1.0 && f_hz > 1_000.0 {
                continue;
            }
            out.push(EditableTestPoint {
                enabled: true,
                function: "ACI".to_string(),
                range_token: tok.to_string(),
                value: val,
                unit: "A".to_string(),
                freq_hz: f_hz,
                range_lock_from: None,
                custom_ref_uncert_ppm: None,
                dmm_range_override: None,
                samples_override: None,
                reject_override: None,
                nplc_override: None,
                aper_override: None,
                soak_delay_secs: None,
                detector_override: PointDetectorChoice::Fluke5790A,
                max_retries: default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: SenseModeChoice::Auto,
                mil6010b_override: None,
                source_footprint_id: None,
                zero_null_action: Default::default(),
            });
        }
    }
    out
}

/// Builds a complete editable protocol combining the calibrator's DCV/OHM/OHM2W/DCI base points
/// with granular Fluke 5790A ACV (all 13 ranges `2.2 mV..1000 V`) and ACI wide-band test points.
pub fn default_editable_points_for_5790a_ac(
    is_datron: bool,
    family: CalibratorFamily,
    has_5725a: bool,
) -> Vec<EditableTestPoint> {
    let base = if is_datron {
        let dm = if family == CalibratorFamily::Datron4708 {
            pandora_instruments::DatronModel::Datron4708
        } else {
            pandora_instruments::DatronModel::Datron4808
        };
        default_editable_points_for_datron_profile(
            dm,
            crate::datron_specs::DatronSpecInterval::Days90,
            VerificationPointProfile::Dmm3458AAligned,
            true,
        )
    } else {
        default_editable_points_for_profile_with_5725a(
            VerificationPointProfile::Dmm3458AAligned,
            has_5725a,
        )
    };
    let mut out: Vec<EditableTestPoint> = base
        .into_iter()
        .filter(|p| {
            !p.is_gate_row()
                && !p.function.eq_ignore_ascii_case("ACV")
                && !p.function.eq_ignore_ascii_case("ACI")
        })
        .collect();
    out.extend(fluke_5790a_granular_acv_points(
        is_datron, family, has_5725a,
    ));
    out.extend(fluke_5790a_granular_aci_points(is_datron));
    insert_required_protocol_gates(out)
}

/// Merges a newly completed [`RangePointResult`] into `existing` according to `stage`:
/// - [`CaptureStageMode::AsFound`]: appends normally as an As-Found row.
/// - [`CaptureStageMode::AsReturned`]: pairs onto the matching As-Found row (`post_stats`,
///   `post_grade`, `pct_of_spec_post`), or promotes `incoming` with `post_stats` populated when
///   run standalone without a prior As-Found pass.
///
/// Pairing onto a row that already holds As-Returned data (a rerun) keeps what is shown identical
/// (the row shows the latest data, the row count is unchanged), but first moves the replaced data
/// to `superseded_post` (oldest first) so it is not lost. `post_run_id` and `post_attempt` name
/// the run whose data is in `post_stats`.
pub fn merge_point_result_for_stage(
    existing: &mut Vec<RangePointResult>,
    mut incoming: RangePointResult,
    stage: CaptureStageMode,
) {
    let inc_target = incoming.nominal_setpoint.unwrap_or(incoming.nominal);
    let tol = (inc_target.abs() * 1e-6).max(1e-12);

    if stage == CaptureStageMode::AsFound {
        // If a standalone As-Returned row already exists with no As-Found readings yet,
        // fill in its As-Found stage instead of duplicating the row.
        if let Some(idx) = existing.iter().position(|r| {
            r.pre_stats.readings.is_empty()
                && r.post_stats.is_some()
                && r.skipped_reason.is_none()
                && r.function
                    .trim()
                    .eq_ignore_ascii_case(incoming.function.trim())
                && r.range_token
                    .trim()
                    .eq_ignore_ascii_case(incoming.range_token.trim())
                && (r.nominal_setpoint.unwrap_or(r.nominal) - inc_target).abs() <= tol
                && (r.freq_hz - incoming.freq_hz).abs() <= 1e-3
        }) {
            let row = &mut existing[idx];
            row.pre_stats = incoming.pre_stats;
            row.pre_grade = incoming.pre_grade;
            row.pct_of_spec_pre = incoming.pct_of_spec_pre;
            row.run_id = incoming.run_id;
            row.attempt = incoming.attempt;
            row.completed_at = incoming.completed_at;
            if incoming.tur.is_some() {
                row.tur = incoming.tur;
            }
            return;
        }
        existing.push(incoming);
        return;
    }

    let post_stats = incoming
        .post_stats
        .clone()
        .unwrap_or_else(|| incoming.pre_stats.clone());
    let post_grade = incoming.post_grade.unwrap_or(incoming.pre_grade);
    let pct_post = incoming
        .pct_of_spec_post
        .unwrap_or(incoming.pct_of_spec_pre);

    // Prefer matching an As-Found row whose `post_stats` is still empty; otherwise update the matching row.
    let match_idx = existing
        .iter()
        .position(|r| {
            r.post_stats.is_none()
                && r.function
                    .trim()
                    .eq_ignore_ascii_case(incoming.function.trim())
                && r.range_token
                    .trim()
                    .eq_ignore_ascii_case(incoming.range_token.trim())
                && (r.nominal_setpoint.unwrap_or(r.nominal) - inc_target).abs() <= tol
                && (r.freq_hz - incoming.freq_hz).abs() <= 1e-3
        })
        .or_else(|| {
            existing.iter().position(|r| {
                r.function
                    .trim()
                    .eq_ignore_ascii_case(incoming.function.trim())
                    && r.range_token
                        .trim()
                        .eq_ignore_ascii_case(incoming.range_token.trim())
                    && (r.nominal_setpoint.unwrap_or(r.nominal) - inc_target).abs() <= tol
                    && (r.freq_hz - incoming.freq_hz).abs() <= 1e-3
            })
        });

    if let Some(idx) = match_idx {
        let row = &mut existing[idx];
        // A rerun: keep the As-Returned data being replaced. `completed_at` is the time of the
        // data currently in `post_stats`, because every merge sets it to the merged result's time.
        if let Some(replaced) = row.post_stats.take() {
            row.superseded_post.push(SupersededPostStage {
                completed_at: row.completed_at,
                run_id: row.post_run_id.clone(),
                attempt: row.post_attempt,
                stats: replaced,
                grade: row.post_grade.unwrap_or(row.pre_grade),
                pct_of_spec: row.pct_of_spec_post.unwrap_or(row.pct_of_spec_pre),
                tur: row.tur,
            });
        }
        row.completed_at = incoming.completed_at;
        row.post_stats = Some(post_stats);
        row.post_grade = Some(post_grade);
        row.pct_of_spec_post = Some(pct_post);
        row.post_run_id = incoming.run_id.clone();
        row.post_attempt = incoming.attempt;
        if incoming.tur.is_some() {
            row.tur = incoming.tur;
        }
    } else {
        // Standalone As-Returned capture: leave As-Found (`pre_stats`) empty so As-Found view
        // never displays As-Returned data.
        incoming.pre_stats =
            SampleBurstStats::compute_with_discard(incoming.nominal, Vec::new(), 0, None);
        incoming.pct_of_spec_pre = 0.0;
        incoming.post_stats = Some(post_stats);
        incoming.post_grade = Some(post_grade);
        incoming.pct_of_spec_post = Some(pct_post);
        incoming.post_run_id = incoming.run_id.clone();
        incoming.post_attempt = incoming.attempt;
        existing.push(incoming);
    }
}

/// Identity of one result record, built without the row number or the completion time, both of
/// which change over a record's life. The owner of the list turns it into whatever key type its
/// views share; the fields mirror a linked-selection record key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RecordKeyParts {
    pub run: Option<String>,
    /// Function, range, target and frequency of the first record of this group, as text.
    pub point: String,
    pub attempt: Option<u32>,
    /// 0, 1, 2 ... among records of the same group, in list order.
    pub ordinal: u32,
}

/// What identifies a point before duplicates are told apart: the same quantities
/// [`merge_point_result_for_stage`] pairs rows by, plus run and attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct PointIdentity {
    pub run_id: Option<String>,
    pub function: String,
    pub range_token: String,
    pub target: f64,
    pub freq_hz: f64,
    pub attempt: Option<u32>,
}

impl PointIdentity {
    /// Equality with the merge's tolerances: relative 1e-6 on the target, 1e-3 Hz on frequency.
    fn same_point(&self, other: &PointIdentity) -> bool {
        let tol = (self.target.abs() * 1e-6).max(1e-12);
        self.run_id == other.run_id
            && self.attempt == other.attempt
            && self.function == other.function
            && self.range_token == other.range_token
            && (self.target - other.target).abs() <= tol
            && (self.freq_hz - other.freq_hz).abs() <= 1e-3
    }

    fn describe(&self) -> String {
        format!(
            "{}|{}|{:e}|{:.3}",
            self.function, self.range_token, self.target, self.freq_hz
        )
    }
}

impl RangePointResult {
    /// The point this record measured, independent of `index` and `completed_at`.
    pub fn point_identity(&self) -> PointIdentity {
        PointIdentity {
            run_id: self.run_id.clone(),
            function: self.function.trim().to_ascii_uppercase(),
            range_token: self.range_token.trim().to_ascii_uppercase(),
            target: self.nominal_setpoint.unwrap_or(self.nominal),
            freq_hz: self.freq_hz,
            attempt: self.attempt,
        }
    }
}

/// Stable key parts for every record of a result list.
///
/// Records the merge would treat as the same point share a group and are told apart by an
/// ordinal counted in list order. A record's key depends only on the records before it, so
/// appending never changes an existing key, and merging an As-Returned result into a row leaves
/// that row's key alone. Records from files without a run id or attempt are keyed the same way
/// (those fields are simply absent).
pub fn record_key_parts(results: &[RangePointResult]) -> Vec<RecordKeyParts> {
    use std::collections::HashMap;
    struct Group {
        identity: PointIdentity,
        point: String,
        count: u32,
    }
    let mut groups: Vec<Group> = Vec::new();
    // Bucket by the exactly-compared fields so lookups stay short on long lists.
    type BucketKey = (Option<String>, Option<u32>, String, String);
    let mut buckets: HashMap<BucketKey, Vec<usize>> = HashMap::new();
    let mut out = Vec::with_capacity(results.len());
    for r in results {
        let id = r.point_identity();
        let bucket = buckets
            .entry((
                id.run_id.clone(),
                id.attempt,
                id.function.clone(),
                id.range_token.clone(),
            ))
            .or_default();
        let found = bucket
            .iter()
            .copied()
            .find(|&g| groups[g].identity.same_point(&id));
        let g = match found {
            Some(g) => g,
            None => {
                groups.push(Group {
                    point: id.describe(),
                    identity: id,
                    count: 0,
                });
                bucket.push(groups.len() - 1);
                groups.len() - 1
            }
        };
        let grp = &mut groups[g];
        out.push(RecordKeyParts {
            run: grp.identity.run_id.clone(),
            point: grp.point.clone(),
            attempt: grp.identity.attempt,
            ordinal: grp.count,
        });
        grp.count += 1;
    }
    out
}

/// Read-only dry-run step describing the exact SCPI/GPIB command sequence, required standard,
/// wiring setup, settling/timeout budget, and NVM write effect of an adjustment campaign.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SimulatedAdjustmentStep {
    pub step_number: usize,
    pub group: String,
    pub title: String,
    pub standard: String,
    pub wiring: String,
    pub soak_secs: f64,
    pub timeout_secs: u64,
    pub calibrator_commands: Vec<String>,
    pub meter_commands: Vec<String>,
    pub nvm_write_effect: String,
}

/// Generates a deterministic, zero-bus-I/O dry-run command & protocol preview for `5. Adjustments`
/// without requiring the expert adjustment unlock password.
pub fn simulate_adjustment_plan(config: &RunConfiguration) -> Vec<SimulatedAdjustmentStep> {
    let mut steps = Vec::new();
    let mut next_no = 1usize;
    let io_to = (config.effective_io_timeout_ms() as u64 / 1_000).max(5);

    if config.operation_mode == OperationMode::ArtifactAdjustment3458A {
        if config.primary_dmm == PrimaryReferenceDmm::Datron4950 {
            let c = &config.artifact_datron4950;
            let amb_cmd = if c.cert_ambient_23c {
                "CERT_AMB DEG23C"
            } else {
                "CERT_AMB DEG20C"
            };
            let mut unlock_cmds = vec![
                "*IDN?".to_string(),
                "DATE? CERTIFIED".to_string(),
                "DATE? BASE".to_string(),
                "TEMP?".to_string(),
                "ENBCAL CERTIFIED".to_string(),
                amb_cmd.to_string(),
            ];
            if c.sync_clock_date {
                unlock_cmds.push("DATE \"<yyyy-mmm-dd hr:nn>\"".to_string());
            }
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "Datron 4950 Pre-Check".to_string(),
                title: "Identify Datron 4950 MTS, Read Dates/Temp & Enter Certified Cal".to_string(),
                standard: "Rear CALIBRATION Switch = ENABLE".to_string(),
                wiring: "Confirm rear-panel CALIBRATION switch = ENABLE (ENBCAL CERTIFIED clears Input Zero stores automatically).".to_string(),
                soak_secs: 2.0,
                timeout_secs: io_to.max(30),
                calibrator_commands: Vec::new(),
                meter_commands: unlock_cmds,
                nvm_write_effect: "Unlocks Datron 4950 Certified Calibration store (factory BASE store remains locked)"
                    .to_string(),
            });
            next_no += 1;
            if c.characterize_2w_lead {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "4950 2W Lead Characterization".to_string(),
                    title: format!("Characterize 2-Wire Ohms Input Lead ({})", c.lead_serial),
                    standard: "Shorted 2-Wire Input Lead".to_string(),
                    wiring: "Plug in nominated 2-wire Ohms lead and short HI/LO at the test end."
                        .to_string(),
                    soak_secs: 10.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![
                        format!("LEAD_NO \"{}\"", c.lead_serial.trim()),
                        "OHMS 10,PCENT_0,TWR,LCL_GUARD".to_string(),
                        "CHSE? LEAD".to_string(),
                    ],
                    nvm_write_effect:
                        "WRITES Datron 4950 2-wire lead serial & resistance correction to NVM"
                            .to_string(),
                });
                next_no += 1;
            }
            if c.run_freq_cal {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "4950 Frequency Calibration".to_string(),
                    title: format!("Frequency Calibration ({:.3} Hz)", c.freq_cal_hz),
                    standard: format!("Certified AC Reference ({:.3} Hz, 1–10 V)", c.freq_cal_hz),
                    wiring: "Apply certified 300 Hz (±10%) 1 V or 10 V AC signal.".to_string(),
                    soak_secs: 10.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![format!("CAL_FREQ? {:.6}", c.freq_cal_hz)],
                    nvm_write_effect: "WRITES Datron 4950 Certified frequency correction"
                        .to_string(),
                });
                next_no += 1;
            }
            if c.run_zero_front {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "4950 Zero Characterization".to_string(),
                    title: "Front 4-Wire Low-Thermal Short Zero (PCENT_0)".to_string(),
                    standard: "Low-Thermal 4-Wire Copper Short".to_string(),
                    wiring: "Connect 4-wire low-thermal short to Front input terminals."
                        .to_string(),
                    soak_secs: 15.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![
                        "DCV 0.1,PCENT_0,LCL_GUARD".to_string(),
                        "CAL?".to_string(),
                    ],
                    nvm_write_effect: "WRITES Datron 4950 Certified zero offset".to_string(),
                });
                next_no += 1;
            }
            for pt in c.char_points.iter().filter(|p| p.enabled) {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: format!("4950 {} Certified Cal", pt.function),
                    title: format!(
                        "Datron 4950 {} {} ({:.7})",
                        pt.function, pt.range_label, pt.exact_ref
                    ),
                    standard: format!("Certified {} Standard ({:.7})", pt.function, pt.exact_ref),
                    wiring: format!(
                        "Apply certified standard for {} {}.",
                        pt.function, pt.range_label
                    ),
                    soak_secs: 20.0,
                    timeout_secs: 300,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![
                        pt.cal_cmd_hint.clone(),
                        format!("CAL? {:.7E}", pt.exact_ref),
                    ],
                    nvm_write_effect: format!(
                        "WRITES Datron 4950 Certified {} {} constant & appends history",
                        pt.function, pt.range_label
                    ),
                });
                next_no += 1;
            }
            let exit_cmd = if c.annotate_exit_date {
                "EXIT DATE".to_string()
            } else {
                "EXIT".to_string()
            };
            let mut commit_cmds = vec![exit_cmd];
            if c.apply_certified_corrections_after {
                commit_cmds.push("CORRECTN CERTIFIED".to_string());
            }
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "Commit & History Archive".to_string(),
                title: "Exit Certified Cal (EXIT DATE), Apply CORRECTN & Store History".to_string(),
                standard: "History Data Storage (<output_dir>/datron4950_history/history.json)"
                    .to_string(),
                wiring: "Return rear CALIBRATION switch to DISABLE after completion.".to_string(),
                soak_secs: 2.0,
                timeout_secs: 30,
                calibrator_commands: Vec::new(),
                meter_commands: commit_cmds,
                nvm_write_effect:
                    "Commits Datron 4950 Certified NVM, stamps date/temp & appends history JSON"
                        .to_string(),
            });
            return steps;
        }
        if !matches!(
            config.primary_dmm,
            PrimaryReferenceDmm::Hp3458A
                | PrimaryReferenceDmm::Datron1281
                | PrimaryReferenceDmm::Datron1271
        ) {
            let dmm_lbl = config.primary_dmm.label();
            let g = &config.artifact_dmm;
            let (unlock_cmd, zero_cmd, selfcal_cmd, dcv_cmd, ohm_cmd, dci_cmd, acv_cmd, save_cmd) =
                match config.primary_dmm {
                    PrimaryReferenceDmm::Datron1271 | PrimaryReferenceDmm::Fluke8508a => (
                        "ENBCAL EXTNL[,<PASS>]".to_string(),
                        "DCV 0.1,RESL7; CAL?".to_string(),
                        "ENBCAL SELF[,<PASS>]; *CAL?".to_string(),
                        format!("DCV 10,RESL7; CAL? {:.9E}", g.exact_dcv_ref),
                        format!("OHMS 10E3,RESL7,FOUR_WR; CAL? {:.9E}", g.exact_ohm_ref),
                        format!("DCI 0.01,RESL7; CAL? {:.9E}", g.exact_dci_ref),
                        format!("ACV 10,RESL6; CAL? {:.9E}", g.exact_acv_ref),
                        "EXITCAL; SELFCORR ON".to_string(),
                    ),
                    PrimaryReferenceDmm::Datron4950 => (
                        "ENBCAL EXTNL[,<PASS>]".to_string(),
                        "DCV 0.1; CAL?".to_string(),
                        "SELFCORR ON".to_string(),
                        format!("DCV 10; CAL? {:.9E}", g.exact_dcv_ref),
                        format!("OHMS 10E3,FOUR_WR; CAL? {:.9E}", g.exact_ohm_ref),
                        format!("DCI 0.01; CAL? {:.9E}", g.exact_dci_ref),
                        format!("ACV 10; CAL? {:.9E}", g.exact_acv_ref),
                        "EXITCAL".to_string(),
                    ),
                    PrimaryReferenceDmm::Keithley2002 | PrimaryReferenceDmm::Keithley2001 => (
                        ":CAL:PROT:INIT (requires front-panel CAL switch)".to_string(),
                        ":CAL:PROT:DC:STEP0 (4-Wire Low-Thermal Short)".to_string(),
                        ":CAL:PROT:AC".to_string(),
                        format!(":CAL:PROT:DC:STEP1 {:.9E}", g.exact_dcv_ref),
                        format!(":CAL:PROT:DC:STEP4 {:.9E}", g.exact_ohm_ref),
                        format!(":CAL:PROT:DC:STEP10 {:.9E}", g.exact_dci_ref),
                        format!(":CAL:PROT:AC:STEP1 {:.9E}", g.exact_acv_ref),
                        ":CAL:PROT:SAVE; :CAL:PROT:LOCK".to_string(),
                    ),
                    PrimaryReferenceDmm::Keithley2182 => (
                        ":CAL:PROT:CODE '<CODE>'; :CAL:PROT:INIT".to_string(),
                        ":CAL:PROT:DC:STEP0 (Ch1 Low-Thermal Short)".to_string(),
                        "(Not applicable on 2182A)".to_string(),
                        format!(":CAL:PROT:DC:STEP1 {:.9E}", g.exact_dcv_ref),
                        "(N/A — Nanovoltmeter)".to_string(),
                        "(N/A — Nanovoltmeter)".to_string(),
                        "(N/A — Nanovoltmeter)".to_string(),
                        ":CAL:PROT:SAVE; :CAL:PROT:LOCK".to_string(),
                    ),
                    PrimaryReferenceDmm::Keithley182 => (
                        "Enable front-panel CAL switch (DDC mode)".to_string(),
                        "C0X (Low-Thermal Short Zero)".to_string(),
                        "(Not applicable on Keithley 182)".to_string(),
                        format!("C1X {:.9E}", g.exact_dcv_ref),
                        "(N/A — Sensitive Digital Voltmeter)".to_string(),
                        "(N/A — Sensitive Digital Voltmeter)".to_string(),
                        "(N/A — Sensitive Digital Voltmeter)".to_string(),
                        "L0X (Store constants to NVM)".to_string(),
                    ),
                    PrimaryReferenceDmm::Hp34420a => (
                        "CAL:SEC:STAT OFF,<CODE>".to_string(),
                        "CONF:VOLT:DC 0.1; CAL:VAL 0; CAL?".to_string(),
                        "(Not applicable on HP 34420A)".to_string(),
                        format!("CONF:VOLT:DC 10; CAL:VAL {:.9E}; CAL?", g.exact_dcv_ref),
                        format!("CONF:FRES 10E3; CAL:VAL {:.9E}; CAL?", g.exact_ohm_ref),
                        "(N/A — Nanovolt / Micro-Ohm Meter)".to_string(),
                        "(N/A — Nanovolt / Micro-Ohm Meter)".to_string(),
                        "CAL:STR '<NOTE>'; CAL:SEC:STAT ON,<CODE>".to_string(),
                    ),
                    PrimaryReferenceDmm::SiglentSdm3065x => (
                        "CAL:SEC:STAT OFF,<CODE>".to_string(),
                        "CONF:VOLT:DC 0.2; CAL:VAL 0; CAL?".to_string(),
                        "(Not applicable on SDM3065X)".to_string(),
                        format!("CONF:VOLT:DC 10; CAL:VAL {:.9E}; CAL?", g.exact_dcv_ref),
                        format!("CONF:FRES 10E3; CAL:VAL {:.9E}; CAL?", g.exact_ohm_ref),
                        format!("CONF:CURR:DC 0.01; CAL:VAL {:.9E}; CAL?", g.exact_dci_ref),
                        format!("CONF:VOLT:AC 10; CAL:VAL {:.9E}; CAL?", g.exact_acv_ref),
                        "CAL:STR '<NOTE>'; CAL:SEC:STAT ON,<CODE>".to_string(),
                    ),
                    _ => unreachable!(),
                };

            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: format!("{dmm_lbl} Pre-Check"),
                title: format!("Identify {dmm_lbl}, Save Pre-Adjustment Backup & Unlock NVM"),
                standard: "Pre-adjustment archive + security unlock".to_string(),
                wiring: "No external standard required yet — confirm rear/front CAL switch if applicable.".to_string(),
                soak_secs: 2.0,
                timeout_secs: io_to.max(30),
                calibrator_commands: Vec::new(),
                meter_commands: vec!["*IDN?".to_string(), unlock_cmd],
                nvm_write_effect: format!("READ-ONLY backup, then unlocks {dmm_lbl} calibration NVM"),
            });
            next_no += 1;

            if g.run_self_cal
                && matches!(
                    config.primary_dmm,
                    PrimaryReferenceDmm::Datron1271
                        | PrimaryReferenceDmm::Fluke8508a
                        | PrimaryReferenceDmm::Keithley2002
                        | PrimaryReferenceDmm::Keithley2001
                )
            {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "Internal Self-Cal".to_string(),
                    title: format!("{dmm_lbl} Internal Self-Calibration"),
                    standard: "Internal Reference (Open / Shorted per manual)".to_string(),
                    wiring: "Disconnect external sources from input terminals.".to_string(),
                    soak_secs: 10.0,
                    timeout_secs: 600,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![selfcal_cmd],
                    nvm_write_effect: format!(
                        "WRITES {dmm_lbl} internal self-calibration constants"
                    ),
                });
                next_no += 1;
            }

            if g.run_zero_front {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "Zero Offset".to_string(),
                    title: format!("{dmm_lbl} Front / Ch1 Zero Short Adjustment"),
                    standard: "Low-Thermal Copper 4-Wire Shorting Plug".to_string(),
                    wiring: "Connect 4-wire low-thermal short to Front / Ch1 input terminals."
                        .to_string(),
                    soak_secs: 20.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![zero_cmd],
                    nvm_write_effect: format!("WRITES {dmm_lbl} zero offset constants to NVM"),
                });
                next_no += 1;
            }

            if g.run_dcv_gain {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "DCV Standard".to_string(),
                    title: format!("{dmm_lbl} DCV Gain Adjustment ({:.7} V)", g.exact_dcv_ref),
                    standard: format!("Certified DCV Reference ({:.7} V)", g.exact_dcv_ref),
                    wiring: "Connect certified DCV reference to Front / Ch1 INPUT HI & LO."
                        .to_string(),
                    soak_secs: 20.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![dcv_cmd],
                    nvm_write_effect: format!("WRITES {dmm_lbl} DCV gain constant to NVM"),
                });
                next_no += 1;
            }

            let is_nvm = matches!(
                config.primary_dmm,
                PrimaryReferenceDmm::Keithley2182 | PrimaryReferenceDmm::Keithley182
            );
            if g.run_ohm_gain && !is_nvm {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "OHM Standard".to_string(),
                    title: format!(
                        "{dmm_lbl} 4-Wire Resistance Gain ({:.4} Ω)",
                        g.exact_ohm_ref
                    ),
                    standard: format!("Certified 4-Wire Resistor ({:.4} Ω)", g.exact_ohm_ref),
                    wiring: "Connect certified 4-wire Kelvin resistance standard.".to_string(),
                    soak_secs: 20.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![ohm_cmd],
                    nvm_write_effect: format!("WRITES {dmm_lbl} resistance gain constant to NVM"),
                });
                next_no += 1;
            }

            let supports_current_ac =
                !is_nvm && config.primary_dmm != PrimaryReferenceDmm::Hp34420a;
            if g.run_dci_gain && supports_current_ac {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "DCI Standard".to_string(),
                    title: format!("{dmm_lbl} DC Current Gain ({:.6} A)", g.exact_dci_ref),
                    standard: format!("Certified DC Current Source ({:.6} A)", g.exact_dci_ref),
                    wiring: "Connect certified DC current source to AMPS / LO terminals."
                        .to_string(),
                    soak_secs: 15.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![dci_cmd],
                    nvm_write_effect: format!("WRITES {dmm_lbl} DCI gain constant to NVM"),
                });
                next_no += 1;
            }

            if g.run_acv_gain && supports_current_ac {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "ACV Standard".to_string(),
                    title: format!(
                        "{dmm_lbl} ACV Gain ({:.5} V @ {:.1} Hz)",
                        g.exact_acv_ref, g.acv_freq_hz
                    ),
                    standard: format!(
                        "Certified ACV Source ({:.5} V @ {:.1} Hz)",
                        g.exact_acv_ref, g.acv_freq_hz
                    ),
                    wiring: "Connect certified AC voltage source to INPUT HI & LO.".to_string(),
                    soak_secs: 15.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![acv_cmd],
                    nvm_write_effect: format!("WRITES {dmm_lbl} ACV gain constant to NVM"),
                });
                next_no += 1;
            }

            if g.store_and_lock {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "Commit & Lock".to_string(),
                    title: format!("Commit {dmm_lbl} NVM Constants & Re-Lock Security"),
                    standard: "None (disconnect external standards)".to_string(),
                    wiring: "Safe to disconnect external standards after save completes."
                        .to_string(),
                    soak_secs: 2.0,
                    timeout_secs: 30,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![save_cmd],
                    nvm_write_effect: format!(
                        "COMMITS {dmm_lbl} calibration constants to NVM and re-locks"
                    ),
                });
            }
            return steps;
        }

        if matches!(
            config.primary_dmm,
            PrimaryReferenceDmm::Datron1281 | PrimaryReferenceDmm::Datron1271
        ) {
            let dmm_lbl = config.primary_dmm.label();
            let d = &config.artifact_datron1281;
            let pass_tok = if d.passnumber.trim().is_empty() {
                String::new()
            } else {
                ",<PASSNUMBER>".to_string()
            };
            let exit_cmd = if d.cal_due_date_stamp.trim().is_empty() {
                "EXITCAL".to_string()
            } else {
                format!("EXITCAL \"{}\"", d.cal_due_date_stamp.trim())
            };
            let cal_mode_note = match d.mode {
                Datron1281AdjustmentMode::CalibratorDriven => {
                    format!(
                        "Calibrator-Driven ({}) with manual gates for external-only standards",
                        config.calibrator_family.short_label()
                    )
                }
                Datron1281AdjustmentMode::SemiManual => {
                    "Semi-Manual (operator gate before each external standard point)".to_string()
                }
            };
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: format!("{dmm_lbl} Pre-Check"),
                title: format!(
                    "Identify {dmm_lbl}, Run *TST? & Save Backup [{}]",
                    d.mode.label()
                ),
                standard: "Rear CAL ENABLE Key = ENABLE".to_string(),
                wiring: format!(
                    "{cal_mode_note}; confirm rear-panel CAL ENABLE switch is set to ENABLE"
                ),
                soak_secs: 5.0,
                timeout_secs: 60,
                calibrator_commands: Vec::new(),
                meter_commands: vec![
                    "*IDN?".to_string(),
                    "*OPT?".to_string(),
                    "*TST?".to_string(),
                    "EXQ?".to_string(),
                ],
                nvm_write_effect: "Read-only pre-adjustment snapshot saved to output folder"
                    .to_string(),
            });
            next_no += 1;

            if d.run_special_internal {
                let mut sp_cmds = vec![format!("ENBCAL SPECIAL{pass_tok}")];
                if let Some(hz) = d.special_line_freq_hz {
                    sp_cmds.push(format!("LINEF {hz}"));
                }
                if d.clear_selfcal_memory {
                    sp_cmds.push("CLRMEM SELF".to_string());
                }
                if d.special_chse_adc {
                    sp_cmds.push("CHSE? ADC".to_string());
                }
                if d.special_chse_dac {
                    sp_cmds.push("CHSE? DAC".to_string());
                }
                if d.special_chse_freq {
                    sp_cmds.push("CHSE? FREQ".to_string());
                }
                sp_cmds.push("EXITCAL".to_string());
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: format!("{dmm_lbl} Special Internal"),
                    title: format!("{dmm_lbl} Special Internal Calibration (ENBCAL SPECIAL / CHSE?)"),
                    standard: "Internal A-D / Optional DAC & Frequency".to_string(),
                    wiring: "Confirm rear CAL ENABLE = ENABLE; disconnect external standards (unless CHSE? DAC/FREQ selected).".to_string(),
                    soak_secs: 5.0,
                    timeout_secs: 600,
                    calibrator_commands: Vec::new(),
                    meter_commands: sp_cmds,
                    nvm_write_effect: format!("WRITES {dmm_lbl} Special Internal calibration constants"),
                });
                next_no += 1;
            }

            if d.run_selfcal_before {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "1281 Pre-Selfcal".to_string(),
                    title: "Pre-Adjustment Internal Selfcal (*CAL?)".to_string(),
                    standard: "Internal Ratio & Zero Reference".to_string(),
                    wiring: "Terminals open / disconnected; rear CAL ENABLE = ENABLE".to_string(),
                    soak_secs: 5.0,
                    timeout_secs: 900,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![
                        format!("ENBCAL SELF{pass_tok}"),
                        "*CAL?".to_string(),
                        "EXQ?; DDQ?".to_string(),
                        exit_cmd.clone(),
                    ],
                    nvm_write_effect: "WRITES Datron 1281 Selfcal NVM constants".to_string(),
                });
                next_no += 1;
            }

            let planned_pts = d.planned_external_points();
            let any_external =
                d.zero_front || d.zero_rear_ch_a || d.zero_rear_ch_b || !planned_pts.is_empty();

            if any_external {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "1281 Unlock EXTNL".to_string(),
                    title: "Unlock External Standard Calibration (ENBCAL EXTNL)".to_string(),
                    standard: "Rear CAL ENABLE Key + Optional Passnumber".to_string(),
                    wiring: "Confirm rear-panel CAL ENABLE switch is set to ENABLE".to_string(),
                    soak_secs: 1.0,
                    timeout_secs: io_to,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![
                        format!("ENBCAL EXTNL{pass_tok}"),
                        "EXQ?; DDQ?".to_string(),
                    ],
                    nvm_write_effect: "Arms Datron 1281 external calibration NVM write mode"
                        .to_string(),
                });
                next_no += 1;
            }

            for (enabled, grp, label, input_cmd) in [
                (
                    d.zero_front,
                    "1281 Front Zero",
                    "Front Terminals 4-Wire Short (CAL?)",
                    "INPUT FRONT",
                ),
                (
                    d.zero_rear_ch_a,
                    "1281 Rear Ch A Zero",
                    "Rear Channel A 4-Wire Short (CAL?)",
                    "INPUT CH_A",
                ),
                (
                    d.zero_rear_ch_b,
                    "1281 Rear Ch B Zero",
                    "Rear Channel B 4-Wire Short (CAL?)",
                    "INPUT CH_B",
                ),
            ] {
                if enabled {
                    steps.push(SimulatedAdjustmentStep {
                        step_number: next_no,
                        group: grp.to_string(),
                        title: label.to_string(),
                        standard: "Low-Thermal Copper 4-Wire Shorting Plug".to_string(),
                        wiring: format!(
                            "Connect 4-wire low-thermal copper short across {label} HI, LO, SENSE HI, SENSE LO"
                        ),
                        soak_secs: 20.0,
                        timeout_secs: 300,
                        calibrator_commands: Vec::new(),
                        meter_commands: vec![
                            input_cmd.to_string(),
                            "DCV 0.1,RESL7,FAST_OFF,FILT_ON".to_string(),
                            "CAL?".to_string(),
                            "EXQ?; DDQ?".to_string(),
                        ],
                        nvm_write_effect: "WRITES Datron 1281 external zero offsets to NVM"
                            .to_string(),
                    });
                    next_no += 1;
                }
            }

            for pt in &planned_pts {
                let cal_q = match pt.cal_value {
                    None => "CAL?".to_string(),
                    Some(v) => format!("CAL? {v:.9E}"),
                };
                let cal_cmds = if pt.manual_only {
                    vec!["(Manual external standard / operator gate)".to_string()]
                } else {
                    vec![format!(
                        "Source {} {} ({} Hz)",
                        pt.source_value, pt.function, pt.source_freq_hz
                    )]
                };
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: format!("1281 {}", pt.function),
                    title: pt.point_label.clone(),
                    standard: if pt.manual_only {
                        "External Standard (Manual Gate)".to_string()
                    } else {
                        format!(
                            "{} Calibrator Stimulus",
                            config.calibrator_family.short_label()
                        )
                    },
                    wiring: if pt.uses_aux_current_terminals {
                        "Connect current source to Front AUX / CURRENT I & LO terminals".to_string()
                    } else {
                        "Connect source/standard to Front INPUT HI / LO (+ 4W Sense for Ohms)"
                            .to_string()
                    },
                    soak_secs: 15.0,
                    timeout_secs: 300,
                    calibrator_commands: cal_cmds,
                    meter_commands: vec![
                        "INPUT FRONT".to_string(),
                        pt.setup_cmd.clone(),
                        cal_q,
                        "EXQ?; DDQ?".to_string(),
                    ],
                    nvm_write_effect: format!(
                        "WRITES Datron 1281 {} calibration constant to NVM",
                        pt.point_label
                    ),
                });
                next_no += 1;
            }

            if d.clear_selfcal_memory {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "1281 Clear Selfcal".to_string(),
                    title: "Clear Internal Selfcal Memory (CLRMEM SELF — Opt-In)".to_string(),
                    standard: "ENBCAL SPECIAL".to_string(),
                    wiring: "Disconnect external standards before clearing Selfcal memory"
                        .to_string(),
                    soak_secs: 2.0,
                    timeout_secs: io_to,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![
                        format!("ENBCAL SPECIAL{pass_tok}"),
                        "CLRMEM SELF".to_string(),
                        "EXQ?; DDQ?".to_string(),
                        exit_cmd.clone(),
                    ],
                    nvm_write_effect: "Clears Datron 1281 Selfcal NVM constants prior to SRCE_CAL?"
                        .to_string(),
                });
                next_no += 1;
            }

            if d.run_source_cal {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "1281 Source Cal".to_string(),
                    title: "Internal Source Characterization (SRCE_CAL?, ~12 min)".to_string(),
                    standard: "ENBCAL EXTNL".to_string(),
                    wiring: "Disconnect all external standards before running SRCE_CAL?"
                        .to_string(),
                    soak_secs: 10.0,
                    timeout_secs: 900,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![
                        format!("ENBCAL EXTNL{pass_tok}"),
                        "SRCE_CAL?".to_string(),
                        "EXQ?; DDQ?".to_string(),
                        exit_cmd.clone(),
                    ],
                    nvm_write_effect: "Characterizes internal Datron 1281 calibration sources"
                        .to_string(),
                });
                next_no += 1;
            }

            if d.run_selfcal_after {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "1281 Post-Selfcal".to_string(),
                    title: "Post-Adjustment Internal Selfcal (*CAL?)".to_string(),
                    standard: "Internal Ratio & Zero Transfer".to_string(),
                    wiring: "Disconnect all external standards before running *CAL?".to_string(),
                    soak_secs: 10.0,
                    timeout_secs: 900,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![
                        format!("ENBCAL SELF{pass_tok}"),
                        "*CAL?".to_string(),
                        "EXQ?; DDQ?".to_string(),
                        exit_cmd.clone(),
                    ],
                    nvm_write_effect:
                        "Propagates primary external references to all derived Datron 1281 ranges"
                            .to_string(),
                });
                next_no += 1;
            }

            let mut fin_cmds = Vec::new();
            if d.enable_selfcorr_after {
                fin_cmds.push("SELFCORR ON".to_string());
            }
            fin_cmds.push(exit_cmd.clone());
            fin_cmds.push("DCV 1000,RESL6,FAST_OFF,FILT_OFF".to_string());
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "1281 Lock & Park".to_string(),
                title: format!("Enable SELFCORR, Commit ({exit_cmd}) & Park 1000 V"),
                standard: "Return rear CAL ENABLE key to NORMAL/DISABLE".to_string(),
                wiring: "Return rear-panel CAL ENABLE switch to DISABLE after completion"
                    .to_string(),
                soak_secs: 1.0,
                timeout_secs: io_to,
                calibrator_commands: Vec::new(),
                meter_commands: fin_cmds,
                nvm_write_effect: format!(
                    "Commits & locks Datron 1281 calibration memory ({exit_cmd})"
                ),
            });
            return steps;
        }

        if config.primary_dmm != PrimaryReferenceDmm::Hp3458A {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "DMM Adjustment".to_string(),
                title: format!(
                    "Automated External Adjustment Not Yet Supported for {}",
                    config.primary_dmm.label()
                ),
                standard: "Supported Reference DMMs: HP 3458A, Datron 1281".to_string(),
                wiring: "Select HP 3458A or Datron 1281 in 1. Bench Connection to run automated DMM adjustment.".to_string(),
                soak_secs: 0.0,
                timeout_secs: 5,
                calibrator_commands: Vec::new(),
                meter_commands: Vec::new(),
                nvm_write_effect: "No NVM writes (unsupported DMM)".to_string(),
            });
            return steps;
        }

        let a = &config.artifact_3458a;
        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "3458A Pre-Check".to_string(),
            title: "Verify NVRAM Backup & Run Pre-Adjustment ACAL DCV".to_string(),
            standard: "Internal Reference".to_string(),
            wiring: "Disconnect external sources; front/rear terminals open".to_string(),
            soak_secs: 5.0,
            timeout_secs: 180,
            calibrator_commands: vec!["(Calibrator not driven in 3458A Artifact Mode)".to_string()],
            meter_commands: vec![
                "END ALWAYS; OFORMAT ASCII; INBUF ON".to_string(),
                "TEMP?; CALNUM?".to_string(),
                "ACAL DCV".to_string(),
                "ERR?".to_string(),
            ],
            nvm_write_effect: "Volatile ACAL RAM only (U180 DCV constants)".to_string(),
        });
        next_no += 1;

        if a.cal_zero_front {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "3458A Front Zero".to_string(),
                title: "Front-Terminal 4-Wire Low-Thermal Short (CAL 0)".to_string(),
                standard: "Low-Thermal Copper Shorting Plug".to_string(),
                wiring: "4-wire copper short across FRONT HI, LO, SENSE HI, SENSE LO".to_string(),
                soak_secs: 30.0,
                timeout_secs: 430,
                calibrator_commands: Vec::new(),
                meter_commands: vec!["CAL 0".to_string(), "ERR?; CAL? 72; CAL? 73".to_string()],
                nvm_write_effect: "WRITES 3458A CAL RAM (front zero offsets)".to_string(),
            });
            next_no += 1;
        }
        if a.cal_zero_rear {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "3458A Rear Zero".to_string(),
                title: "Rear-Terminal 4-Wire Low-Thermal Short (CAL 0)".to_string(),
                standard: "Low-Thermal Copper Shorting Plug".to_string(),
                wiring: "Set Front/Rear switch to REAR; 4-wire short across REAR terminals"
                    .to_string(),
                soak_secs: 30.0,
                timeout_secs: 430,
                calibrator_commands: Vec::new(),
                meter_commands: vec!["CAL 0".to_string(), "ERR?".to_string()],
                nvm_write_effect: "WRITES 3458A CAL RAM (rear zero offsets)".to_string(),
            });
            next_no += 1;
        }
        if a.cal_10v_enabled {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "3458A 10 V DC".to_string(),
                title: format!("10 V DC External Reference (CAL 10: {:+.7} V)", a.exact_10v),
                standard: "Fluke 732B / 732C 10 V DC Reference".to_string(),
                wiring: "Low-thermal PTFE twisted pair to 3458A HI / LO (Guard to Guard)"
                    .to_string(),
                soak_secs: 60.0,
                timeout_secs: 180,
                calibrator_commands: Vec::new(),
                meter_commands: vec![
                    format!("CAL {:.7},<SECURITY_CODE>", a.exact_10v),
                    "ERR?; CAL? 72; CAL? 1; CAL? 2".to_string(),
                ],
                nvm_write_effect: "WRITES 3458A CAL RAM (10 V DC reference gain & CALNUM +1)"
                    .to_string(),
            });
            next_no += 1;
        }
        if a.cal_10k_enabled {
            let ocomp_cmd = if a.cal_10k_ocomp_on {
                "OCOMP ON"
            } else {
                "OCOMP OFF"
            };
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "3458A 10 kΩ".to_string(),
                title: format!(
                    "10000 Ω Resistance External Reference (CAL 10000: {:.4} Ω)",
                    a.exact_10k_ohm
                ),
                standard: "Fluke 742A-10k / SR104 10 kΩ Standard".to_string(),
                wiring: "4-Wire Kelvin shielded leads to HI, LO, SENSE HI, SENSE LO".to_string(),
                soak_secs: 60.0,
                timeout_secs: 680,
                calibrator_commands: Vec::new(),
                meter_commands: vec![
                    ocomp_cmd.to_string(),
                    format!("DELAY {:.4}", a.cal_10k_delay_secs),
                    format!("CAL {:.5},<SECURITY_CODE>", a.exact_10k_ohm),
                    "ERR?; CAL? 73; CAL? 3".to_string(),
                ],
                nvm_write_effect: "WRITES 3458A CAL RAM (10 kΩ reference & CALNUM +1)".to_string(),
            });
            next_no += 1;
        }
        if a.scal_freq_1e5_enabled {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "3458A SCAL Freq".to_string(),
                title:
                    "AC Service Cal Line A — Frequency Adjustment (3 V rms, 100 kHz -> SCAL 1E5)"
                        .to_string(),
                standard: "RF Synthesizer + 50 Ω Load (03458-90017 p. 32)".to_string(),
                wiring: "Synthesizer -> short 50 Ω BNC + 50 Ω load -> Front HI/LO (Guard To LO)"
                    .to_string(),
                soak_secs: 10.0,
                timeout_secs: 180,
                calibrator_commands: Vec::new(),
                meter_commands: vec!["SCAL 1E5,<SECURITY_CODE>".to_string(), "ERR?".to_string()],
                nvm_write_effect: "WRITES 3458A CAL RAM (internal crystal frequency constant)"
                    .to_string(),
            });
            next_no += 1;
        }
        if a.scal_10v_enabled {
            for (line, freq, desc) in [
                ("Line B", "100 kHz", "Low-freq. voltage reference"),
                ("Line C", "2 MHz", "Time interpolator & flatness"),
                ("Line D", "8 MHz", "Flatness adjustment"),
            ] {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "3458A SCAL 10V".to_string(),
                    title: format!(
                        "AC Service Cal {line} — 10 V Range {desc} (3 V rms, {freq} -> SCAL 10)"
                    ),
                    standard: "RF Synthesizer + 50 Ω Load (03458-90017 p. 32)".to_string(),
                    wiring: "Synthesizer -> 50 Ω load -> Front HI/LO (Guard To LO)".to_string(),
                    soak_secs: 10.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec!["SCAL 10,<SECURITY_CODE>".to_string(), "ERR?".to_string()],
                    nvm_write_effect: "WRITES 3458A CAL RAM (10 V AC HF DAC / interpolator)"
                        .to_string(),
                });
                next_no += 1;
            }
        }
        if a.scal_1v_enabled {
            for (line, freq, desc) in [
                ("Line E", "100 kHz", "Low-freq. voltage reference"),
                ("Line F", "8 MHz", "Flatness adjustment"),
            ] {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "3458A SCAL 1V".to_string(),
                    title: format!(
                        "AC Service Cal {line} — 1 V Range {desc} (1 V rms, {freq} -> SCAL 1)"
                    ),
                    standard: "RF Synthesizer + 50 Ω Load (03458-90017 p. 32)".to_string(),
                    wiring: "Synthesizer -> 50 Ω load -> Front HI/LO (Guard To LO)".to_string(),
                    soak_secs: 10.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec!["SCAL 1,<SECURITY_CODE>".to_string(), "ERR?".to_string()],
                    nvm_write_effect: "WRITES 3458A CAL RAM (1 V AC HF flatness)".to_string(),
                });
                next_no += 1;
            }
        }
        if a.scal_100mv_enabled {
            for (line, freq, desc) in [
                ("Line G", "100 kHz", "Low-freq. voltage reference"),
                ("Line H", "8 MHz", "Flatness adjustment"),
            ] {
                steps.push(SimulatedAdjustmentStep {
                    step_number: next_no,
                    group: "3458A SCAL 100mV".to_string(),
                    title: format!(
                        "AC Service Cal {line} — 100 mV Range {desc} (100 mV rms, {freq} -> SCAL .1)"
                    ),
                    standard: "RF Synthesizer + 50 Ω Load (03458-90017 p. 32)".to_string(),
                    wiring: "Synthesizer -> 50 Ω load -> Front HI/LO (Guard To LO)".to_string(),
                    soak_secs: 10.0,
                    timeout_secs: 180,
                    calibrator_commands: Vec::new(),
                    meter_commands: vec![
                        "SCAL .1,<SECURITY_CODE>".to_string(),
                        "ERR?".to_string(),
                    ],
                    nvm_write_effect: "WRITES 3458A CAL RAM (100 mV AC HF flatness)".to_string(),
                });
                next_no += 1;
            }
        }
        if !a.calstr_stamp.trim().is_empty() || a.run_acal_all_after {
            let mut m_cmds = Vec::new();
            if !a.calstr_stamp.trim().is_empty() {
                m_cmds.push("CALSTR '<STAMP>',<SECURITY_CODE>".to_string());
            }
            if a.run_acal_all_after {
                m_cmds.push("ACAL ALL".to_string());
            }
            m_cmds.push("CALNUM?; TEMP?; ERR?".to_string());
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "3458A Finalize".to_string(),
                title: "Record CALSTR Audit Stamp & Post-Adjustment ACAL ALL (~12 min)".to_string(),
                standard: "Internal ACAL Transfer".to_string(),
                wiring: "Disconnect external standards before ACAL ALL".to_string(),
                soak_secs: 10.0,
                timeout_secs: 900,
                calibrator_commands: Vec::new(),
                meter_commands: m_cmds,
                nvm_write_effect: "WRITES CALSTR string + updates all ACAL constants".to_string(),
            });
        }
        return steps;
    }

    if config.calibrator_family.is_fluke_5450a() {
        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "5450A Pre-Check".to_string(),
            title: "Poll Fluke 5450A Status & Rear CALIBRATION Switch (STAT;)".to_string(),
            standard: "Rear Panel CALIBRATION / SP CAL Switch".to_string(),
            wiring: "5450A in OPEN; confirm 4W/2W leads and rear switch position before writes."
                .to_string(),
            soak_secs: 1.0,
            timeout_secs: io_to,
            calibrator_commands: vec![
                "OPEN;".to_string(),
                "STAT;".to_string(),
                "VALUE;".to_string(),
            ],
            meter_commands: vec!["END ALWAYS; OFORMAT ASCII; TARM HOLD".to_string()],
            nvm_write_effect: "Read-only status & characterized value query (zero EAROM writes)"
                .to_string(),
        });
        next_no += 1;

        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "5450A 2W Enh".to_string(),
            title: "Volatile 2-Wire Enhancement (24 h, CALIBRATION Switch DISABLED)".to_string(),
            standard: "Measured 2-Wire Lead Short Resistance".to_string(),
            wiring: "Connect 2-wire leads to Reference DMM; rear CALIBRATION switch = DISABLED."
                .to_string(),
            soak_secs: 5.0,
            timeout_secs: io_to.max(30),
            calibrator_commands: vec![
                "2 WIRE COMP ON;".to_string(),
                "ENTRY <measured_short_ohms>;".to_string(),
                "ENTRY MODE;".to_string(),
                "ENTER;".to_string(),
                "STAT;".to_string(),
            ],
            meter_commands: vec!["OHM 10; NPLC 50; TARM SGL,1".to_string()],
            nvm_write_effect: "Updates volatile 2-Wire Enhancement RAM (no EAROM write)"
                .to_string(),
        });
        next_no += 1;

        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "5450A SPCAL".to_string(),
            title: "Non-Volatile SPCAL EAROM Adjustment (SP CAL + CALIBRATION ENABLE)".to_string(),
            standard: "Reference DMM (3458A) or MIL 6010B DCC Bridge (1 Ω .. 100 kΩ)".to_string(),
            wiring: "4-Wire Kelvin (or 2W for 2W Short); rear SP CAL + CALIBRATION ENABLE."
                .to_string(),
            soak_secs: 10.0,
            timeout_secs: io_to.max(60),
            calibrator_commands: vec![
                "STAT;  (verify SPCAL mode)".to_string(),
                "OHMS <nominal_ohms>;".to_string(),
                "ENTRY <measured_actual_ohms>;".to_string(),
                "VALUE;".to_string(),
                "OPEN;".to_string(),
            ],
            meter_commands: vec!["OHMF <range>; OCOMP ON; NPLC 50; TARM SGL,1".to_string()],
            nvm_write_effect: "WRITES Fluke 5450A non-volatile SPCAL EAROM cardinal constant"
                .to_string(),
        });
        next_no += 1;

        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "5450A Personality".to_string(),
            title: "Optional PERSONALITY String & Return to OPEN".to_string(),
            standard: "Rear Panel CALIBRATION Switch = ENABLE".to_string(),
            wiring: "Return rear CALIBRATION switch to DISABLE after completion.".to_string(),
            soak_secs: 1.0,
            timeout_secs: io_to,
            calibrator_commands: vec![
                "STAT;".to_string(),
                "PERSONALITY <<=8 chars>;".to_string(),
                "OPEN;".to_string(),
            ],
            meter_commands: Vec::new(),
            nvm_write_effect: "WRITES Fluke 5450A EAROM personality identifier".to_string(),
        });
        return steps;
    }

    if config.calibrator_family == CalibratorFamily::Fluke5440B {
        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "5440B Dry-Run".to_string(),
            title: "[DRY-RUN ONLY] Fluke 5440A/B Standby & Pre-Check".to_string(),
            standard: "External 10 V DC Reference & 10 kΩ / 1 Ω Artifacts (OEM Manual)".to_string(),
            wiring:
                "Calibrator in STBY; live hardware NVM adjustment blocked pending OEM sign-off."
                    .to_string(),
            soak_secs: 2.0,
            timeout_secs: io_to,
            calibrator_commands: vec!["OUT 0V; STBY;".to_string(), "RPT_CAL?;".to_string()],
            meter_commands: vec!["END ALWAYS; OFORMAT ASCII; TARM HOLD".to_string()],
            nvm_write_effect: "DRY-RUN PREVIEW ONLY (live hardware NVM writes blocked)".to_string(),
        });
        next_no += 1;

        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "5440B DCV Ref".to_string(),
            title: "[DRY-RUN ONLY] Fluke 5440A/B 10 V DC Reference Verification Transfer"
                .to_string(),
            standard: "Fluke 732B / 732C 10 V DC Standard".to_string(),
            wiring: "4-Wire Kelvin PTFE leads (HI/LO/SENSE HI/SENSE LO) to Reference DMM."
                .to_string(),
            soak_secs: 15.0,
            timeout_secs: 60,
            calibrator_commands: vec!["OUT 10.000000V; OPER;".to_string(), "STBY;".to_string()],
            meter_commands: vec!["DCV 10; NPLC 100; AZERO ON; TARM SGL,1".to_string()],
            nvm_write_effect: "DRY-RUN PREVIEW ONLY (zero NVM writes on live hardware)".to_string(),
        });
        return steps;
    }

    if config.calibrator_family == CalibratorFamily::Datron4200A {
        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "4200A Enable".to_string(),
            title: "[DRY-RUN ONLY] Datron 4200A Standby & Rear Calibration Key Enable".to_string(),
            standard: "Rear Panel CAL Key Switch".to_string(),
            wiring: "Turn rear Calibration Enable key switch to ENABLE before W1=.".to_string(),
            soak_secs: 2.0,
            timeout_secs: io_to,
            calibrator_commands: vec![
                "O0=".to_string(),
                "V2=".to_string(),
                "W1=".to_string(),
                "I=".to_string(),
            ],
            meter_commands: vec!["END ALWAYS; OFORMAT ASCII; TARM HOLD".to_string()],
            nvm_write_effect: "DRY-RUN PREVIEW ONLY (Datron 4200A AC-only Sec. 8)".to_string(),
        });
        next_no += 1;

        let enabled = |code: &str| {
            config
                .enabled_functions
                .iter()
                .any(|f| f.trim().eq_ignore_ascii_case(code))
        };

        if enabled("ACV") || config.enabled_functions.is_empty() {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "4200A ACV (F1)".to_string(),
                title: "AC Voltage Midband & Flatness Adjustment (F1, R2..R8, 10 Hz .. 1 MHz)"
                    .to_string(),
                standard: if config.use_5790a_for_acv {
                    "Fluke 5790A AC Measurement Standard".to_string()
                } else {
                    format!("{} ACV Reference", config.primary_dmm.label())
                },
                wiring: "AC Output HI/LO/Guard (HV > 75 V RMS interlock on R8 Opt 10).".to_string(),
                soak_secs: 15.0,
                timeout_secs: 90,
                calibrator_commands: vec![
                    "O0=; F1R6S1=; M10.000000=; H1.0000e+3=; O1=".to_string(),
                    "C2=; M<measured_rms_V>=; C0=".to_string(),
                ],
                meter_commands: if config.use_5790a_for_acv {
                    vec!["INPUT1; RANGE 22; HIRES ON; TRIG; VAL?".to_string()]
                } else {
                    vec!["SETACV SYNC; ACV 10; LFILTER ON; NPLC 100; TARM SGL,1".to_string()]
                },
                nvm_write_effect: "DRY-RUN PREVIEW ONLY (Datron 4200A ACV NVM constants)"
                    .to_string(),
            });
            next_no += 1;
        }

        if enabled("ACI") {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "4200A ACI (F3)".to_string(),
                title:
                    "AC Current Option 30 Adjustment (F3, R1..R5, 100 µA .. 1 A, 10 Hz .. 5 kHz)"
                        .to_string(),
                standard: format!("{} ACI / External Shunt", config.primary_dmm.label()),
                wiring: "Dedicated AC Current I+ / I- terminals (Option 30).".to_string(),
                soak_secs: 15.0,
                timeout_secs: 90,
                calibrator_commands: vec![
                    "O0=; V2=".to_string(),
                    "F3R3S0=; M10.0000e-3=; H1.0000e+3=; O1=".to_string(),
                    "C2=; M<measured_rms_A>=; C0=".to_string(),
                ],
                meter_commands: vec!["ACI 1E-2; NPLC 100; TARM SGL,1".to_string()],
                nvm_write_effect: "DRY-RUN PREVIEW ONLY (Datron 4200A ACI Opt 30 constants)"
                    .to_string(),
            });
            next_no += 1;
        }

        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "4200A Lock".to_string(),
            title: "Return to Standby & Re-Lock Calibration Memory (W0=)".to_string(),
            standard: "Rear Panel CAL Key Switch".to_string(),
            wiring: "Turn rear Calibration Enable key switch back to NORMAL after W0=.".to_string(),
            soak_secs: 1.0,
            timeout_secs: io_to,
            calibrator_commands: vec!["O0=".to_string(), "W0=".to_string(), "V2=".to_string()],
            meter_commands: vec!["TARM AUTO".to_string()],
            nvm_write_effect: "Disables NVM write access (W0=)".to_string(),
        });
        return steps;
    }

    if config.calibrator_family.is_datron() {
        let model_lbl = config.calibrator_family.short_label();
        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "Datron Enable".to_string(),
            title: format!("{model_lbl} Standby & Rear Calibration Key Enable"),
            standard: "Rear Panel CAL Key Switch".to_string(),
            wiring: "Turn rear Calibration Enable key switch to ENABLE before W1=".to_string(),
            soak_secs: 2.0,
            timeout_secs: io_to,
            calibrator_commands: vec![
                "O0=".to_string(),
                "V2=".to_string(),
                "W1=".to_string(),
                "I=".to_string(),
            ],
            meter_commands: vec!["END ALWAYS; OFORMAT ASCII; TARM HOLD".to_string()],
            nvm_write_effect: "Unlocks NVM calibration mode (no constants altered yet)".to_string(),
        });
        next_no += 1;

        let enabled = |code: &str| {
            config
                .enabled_functions
                .iter()
                .any(|f| f.trim().eq_ignore_ascii_case(code))
        };

        if enabled("DCV") {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "DCV Zero".to_string(),
                title: "DCV Range Zero Adjustment (10 mV .. 100 V / 1000 V)".to_string(),
                standard: "HP 3458A (100 mV DCV, NPLC 100)".to_string(),
                wiring: "Lead Setup RS1 (4-wire Kelvin Hi/Lo + Sense) -> RS2 for R8 (1000 V)"
                    .to_string(),
                soak_secs: 10.0,
                timeout_secs: 60,
                calibrator_commands: vec![
                    "O0=; F0R3S0G0=; M0.000000=; O1=".to_string(),
                    "C1=".to_string(),
                    "M<measured_zero_V>=; C0=".to_string(),
                    "(Repeat for R4, R5 S1=, R6 S1=, R7 S1=, and R8 S0= if HV unlocked)"
                        .to_string(),
                ],
                meter_commands: vec!["DCV 0.1; NPLC 100; AZERO ON; TARM SGL,1".to_string()],
                nvm_write_effect: "WRITES Datron NVM DCV Zero constants on each C0=".to_string(),
            });
            next_no += 1;

            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "DCV Gain".to_string(),
                title: "DCV +FS (C2) & -FS (C3) Full-Scale Gain Adjustment".to_string(),
                standard: "HP 3458A DCV + Fluke 752A Divider (on 1000 V)".to_string(),
                wiring: "Lead Setup RS1 (100 µV .. 100 V) / RS2 (1000 V 2-wire S0=)".to_string(),
                soak_secs: 15.0,
                timeout_secs: 60,
                calibrator_commands: vec![
                    "F0R6S1=; M+10.000000=; O1=".to_string(),
                    "C2=; M<measured_+FS_V>=; C0=".to_string(),
                    "M-10.000000=; O1=".to_string(),
                    "C3=; M<measured_-FS_V>=; C0=".to_string(),
                ],
                meter_commands: vec!["DCV 10; NPLC 100; AZERO ON; TARM SGL,1".to_string()],
                nvm_write_effect: "WRITES Datron NVM +FS (C2) and -FS (C3) gain constants on C0="
                    .to_string(),
            });
            next_no += 1;
        }

        if enabled("OHM") || enabled("OHM2W") {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "OHM 4W -> 2W".to_string(),
                title: "Cardinal Resistance True-Value Store (4W All Ranges BEFORE 2W R2..R7)"
                    .to_string(),
                standard: "HP 3458A OHMF (OCOMP ON <= 100 kΩ, OCOMP OFF >= 1 MΩ)".to_string(),
                wiring: "Lead Setup RS1-4W (Hi/Lo/Sense/Guard), then RS1-2W (Hi/Lo only)"
                    .to_string(),
                soak_secs: 15.0,
                timeout_secs: 90,
                calibrator_commands: vec![
                    "O0=; F4R2S1G0=; M1=; O1=  (4-Wire 10 Ω .. R9 100 MΩ S0=)".to_string(),
                    "M<measured_true_ohms>=; C0=  (Stores true cardinal value in NVM)".to_string(),
                    "O0=; F4R2S0G0=; M1=; O1=  (2-Wire lead comp 10 Ω .. 1 MΩ AFTER 4W!)"
                        .to_string(),
                    "M<measured_2w_ohms>=; C0=".to_string(),
                ],
                meter_commands: vec![
                    "OHMF <decade>; OCOMP ON; DELAY 0.2; NPLC 100; TARM SGL,1  (<= 100 kΩ)"
                        .to_string(),
                    "OHMF <decade>; OCOMP OFF; DELAY -1; NPLC 100; TARM SGL,1  (>= 1 MΩ)"
                        .to_string(),
                ],
                nvm_write_effect: "WRITES Datron NVM stored resistance displays on each C0="
                    .to_string(),
            });
            next_no += 1;
        }

        if enabled("ACV") {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "ACV Routine".to_string(),
                title: "AC Voltage Midband & High-Frequency Flatness Adjustment (F1)".to_string(),
                standard: if config.use_5790a_for_acv {
                    "Fluke 5790A AC Measurement Standard".to_string()
                } else {
                    "HP 3458A SETACV SYNC".to_string()
                },
                wiring: "Lead Setup RS1 (S1= on R5..R6 only; S0= on R2..R4 & R7..R8)".to_string(),
                soak_secs: 15.0,
                timeout_secs: 90,
                calibrator_commands: vec![
                    "O0=; F1R6S1=; M10.000000=; H1.0000e+3=; O1=".to_string(),
                    "C2=; M<measured_rms_V>=; C0=".to_string(),
                ],
                meter_commands: if config.use_5790a_for_acv {
                    vec!["INPUT1; RANGE 22; HIRES ON; TRIG; VAL?".to_string()]
                } else {
                    vec!["SETACV SYNC; ACV 10; LFILTER ON; NPLC 100; TARM SGL,1".to_string()]
                },
                nvm_write_effect: "WRITES Datron NVM Opt 20 ACV constants on C0=".to_string(),
            });
            next_no += 1;
        }

        if enabled("DCI") || enabled("ACI") {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: "DCI / ACI".to_string(),
                title: "Option 40 Current Zero & Full-Scale Adjustment (F2 / F3)".to_string(),
                standard: "HP 3458A DCI/ACI (<= 1 A) or External Shunt + DMM".to_string(),
                wiring: "Lead Setup RS3 (I+ / I- dedicated current binding posts)".to_string(),
                soak_secs: 15.0,
                timeout_secs: 90,
                calibrator_commands: vec![
                    "O0=; V2=  (Verify standby turnaround before F2=/F3=)".to_string(),
                    "F2R1S0=; M0.000000=; O1=; C1=; M<zero_A>=; C0=".to_string(),
                    "M+100.0000=; O1=; C2=; M<+FS_A>=; C0=".to_string(),
                    "M-100.0000=; O1=; C3=; M<-FS_A>=; C0=".to_string(),
                ],
                meter_commands: vec!["DCI 1E-4; NPLC 100; TARM SGL,1".to_string()],
                nvm_write_effect: "WRITES Datron NVM Opt 40 current constants on C0=".to_string(),
            });
            next_no += 1;
        }

        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "Datron Lock".to_string(),
            title: "Return to Standby & Re-Lock Calibration Memory (W0=)".to_string(),
            standard: "Rear Panel CAL Key Switch".to_string(),
            wiring: "Turn rear Calibration Enable key switch back to NORMAL after W0=".to_string(),
            soak_secs: 1.0,
            timeout_secs: io_to,
            calibrator_commands: vec!["O0=".to_string(), "W0=".to_string(), "V2=".to_string()],
            meter_commands: vec!["TARM AUTO".to_string()],
            nvm_write_effect: "Disables NVM write access (W0=)".to_string(),
        });
        return steps;
    }

    // Fluke 5700A / 5720A / 5730A ArtifactAdjustment or RangeAdjustment
    let is_5730a = config.calibrator_family == CalibratorFamily::Fluke5730A;
    let security_note = if is_5730a {
        "Send CAL_SECURE OFF, <passcode> (5730A electronic security)"
    } else {
        "Verify rear panel CAL switch = ENABLE via ISR? / CAL_CONF?"
    };
    steps.push(SimulatedAdjustmentStep {
        step_number: next_no,
        group: "Pre-Backup".to_string(),
        title: format!("Capture Verified Pre-Adjustment Constant Vault Backup & {security_note}"),
        standard: "Internal EEPROM Vault".to_string(),
        wiring: "Calibrator in STBY; all outputs de-energized".to_string(),
        soak_secs: 2.0,
        timeout_secs: io_to,
        calibrator_commands: if is_5730a {
            vec![
                "STBY; *WAI".to_string(),
                "CAL_CLST? CAL / PREVIOUS (full SHA-256 JSON backup)".to_string(),
                "CAL_SECURE OFF, <PASSCODE>; *WAI".to_string(),
            ]
        } else {
            vec![
                "STBY; *WAI".to_string(),
                "CAL_CLST? CAL / PREVIOUS (full SHA-256 JSON backup)".to_string(),
                "ISR?; FAULT?".to_string(),
            ]
        },
        meter_commands: vec!["END ALWAYS; OFORMAT ASCII; TARM HOLD".to_string()],
        nvm_write_effect: "Read-only backup written to local disk before any adjustment"
            .to_string(),
    });
    next_no += 1;

    if config.operation_mode == OperationMode::ArtifactAdjustment57xx {
        let artifacts = [
            (
                "Pre-Cal History",
                "Read Out Stored CAL_RPT? CHECK & CAL_RPT? CAL Reports + Set CAL_TEMP from THP Sensor",
                "Calibrator Internal History & Lab THP Sensor",
                "Calibrator in STBY; all outputs de-energized (CAL_ZERO is not executed)",
                5.0,
                120u64,
                vec![
                    "STBY; *WAI".to_string(),
                    "CAL_RPT? CHECK".to_string(),
                    "CAL_RPT? CAL".to_string(),
                    if config.lab_config.sensors.is_active() {
                        format!(
                            "CAL_TEMP <Lab Sensor: {}> (fallback {:.2} C)",
                            config.lab_config.sensors.summary_badge(),
                            config.ambient_temp_c
                        )
                    } else if config.env_sensor.enabled {
                        format!(
                            "CAL_TEMP <THP {}:{}> (fallback {:.2} C)",
                            config.env_sensor.host, config.env_sensor.port, config.ambient_temp_c
                        )
                    } else {
                        format!("CAL_TEMP {:.2}", config.ambient_temp_c)
                    },
                ],
                "Read-only pre-adjustment report archival to local disk + ambient temperature entry",
            ),
            (
                "10 V DC Artifact",
                "10 V DC Reference Standard Calibration (+10 V)",
                "Fluke 732B / 732C 10 V DC Standard",
                "Connect 732B +10 V low-thermal leads to 57xx OUTPUT HI/LO & SENSE HI/LO",
                60.0,
                420,
                vec![
                    format!("CALIBRATE {:.7}V; *OPC?", config.artifact_10v_pos),
                    "FAULT?; CAL_SHIFT? DC11V".to_string(),
                ],
                "Updates volatile CAL RAM 6.5 V / 13 V reference & DCV ratios",
            ),
            (
                "10 kΩ Artifact",
                "10 kΩ Resistance Standard Calibration",
                "Fluke 742A-10k 10 kΩ Standard",
                "Connect 742A-10k 4-Wire Kelvin leads to OUTPUT HI/LO & SENSE HI/LO (EXTGUARD OFF)",
                60.0,
                600,
                vec![
                    format!("CALIBRATE {:.5}OHM; *OPC?", config.artifact_10k_ohm),
                    "FAULT?; CAL_SHIFT? OHM10K".to_string(),
                ],
                "Updates volatile CAL RAM 10 kΩ reference & resistance ladder",
            ),
            (
                "1 Ω Artifact",
                "1 Ω Resistance Standard Calibration",
                "Fluke 742A-1 1 Ω Standard",
                "Connect 742A-1 4-Wire Kelvin leads to OUTPUT HI/LO & SENSE HI/LO",
                60.0,
                420,
                vec![
                    format!("CALIBRATE {:.7}OHM; *OPC?", config.artifact_1_ohm),
                    "FAULT?; CAL_SHIFT? OHM1".to_string(),
                ],
                "Updates volatile CAL RAM 1 Ω / low-ohms & high-current shunts",
            ),
        ];
        for (grp, ttl, std_lbl, wir, soak, tout, cmds, eff) in artifacts {
            steps.push(SimulatedAdjustmentStep {
                step_number: next_no,
                group: grp.to_string(),
                title: ttl.to_string(),
                standard: std_lbl.to_string(),
                wiring: wir.to_string(),
                soak_secs: soak,
                timeout_secs: tout,
                calibrator_commands: cmds,
                meter_commands: Vec::new(),
                nvm_write_effect: eff.to_string(),
            });
            next_no += 1;
        }
        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: "Review & Store".to_string(),
            title: "Inspect CAL_RPT? CHECK Shift Table & Operator Gate before CAL_STORE"
                .to_string(),
            standard: "Operator Confirmation Gate".to_string(),
            wiring: "Disconnect external standards; return rear CAL switch to NORMAL after store"
                .to_string(),
            soak_secs: 2.0,
            timeout_secs: 60,
            calibrator_commands: vec![
                "CAL_RPT? CHECK".to_string(),
                if config.perform_adjustment {
                    "CAL_STORE; *WAI  (Only after explicit ConfirmCalStore operator gate!)"
                        .to_string()
                } else {
                    "(Skipped: 'Store Constants' is unchecked -> Read-Only Check Mode)".to_string()
                },
            ],
            meter_commands: Vec::new(),
            nvm_write_effect: if config.perform_adjustment {
                "WRITES EEPROM ACTIVE constants, copies old ACTIVE -> PREVIOUS, resets TW1..TW60 = 1.0"
                    .to_string()
            } else {
                "READ-ONLY: No EEPROM write performed".to_string()
            },
        });
        return steps;
    }

    // RangeAdjustment (`CAL_RNG <token>, <measured>`) across enabled functions
    for pt in crate::manual_specs::RANGE_ADJUST_POINTS {
        let fn_enabled = config
            .enabled_functions
            .iter()
            .any(|f| f.trim().eq_ignore_ascii_case(pt.function));
        if !fn_enabled {
            continue;
        }
        let hv_skip = pt.requires_hv_unlock && !config.allow_hv_above_100v;
        let use_5790a = (pt.function == "ACV" && config.use_5790a_for_acv)
            || (pt.function == "ACI" && config.use_5790a_for_aci);
        let std_name = if use_5790a {
            "Fluke 5790A AC Standard"
        } else {
            "HP 3458A Reference DMM"
        };
        let wiring = match pt.function {
            "OHM" if pt.requires_ext_sense => "4-Wire Kelvin OUTPUT HI/LO + SENSE HI/LO",
            "OHM" => "2-Wire Shielded OUTPUT HI/LO (EXTSENSE OFF on 100 MΩ)",
            "DCI" | "ACI" => "Current Post (AUX / OUTPUT HI) -> 3458A I / External Shunt",
            _ if pt.requires_hv_unlock => "HV Low-Loss Shielded Leads (> 42 V safety gate)",
            _ => "Low-Thermal Shielded Leads OUTPUT HI/LO",
        };
        let mut cal_cmds = vec![if pt.freq_hz > 0.0 {
            format!("OUT {}{}, {}HZ; *WAI", pt.cal_value, pt.unit, pt.freq_hz)
        } else {
            format!("OUT {}{}; *WAI", pt.cal_value, pt.unit)
        }];
        if pt.function == "OHM" {
            if pt.cal_value.abs() <= 19_000.0 {
                cal_cmds.push(format!(
                    "RCOMP OFF; EXTSENSE {}; *WAI",
                    if pt.requires_ext_sense { "ON" } else { "OFF" }
                ));
            } else {
                cal_cmds.push(format!(
                    "EXTSENSE {}; *WAI",
                    if pt.requires_ext_sense { "ON" } else { "OFF" }
                ));
            }
        }
        cal_cmds.push("OPER; *WAI".to_string());
        if config.perform_adjustment && !hv_skip {
            cal_cmds.push(format!(
                "CAL_RNG {}, <measured_true_{}>; *WAI",
                pt.range_token, pt.unit
            ));
        }
        let meter_cmd = if use_5790a {
            format!(
                "RANGE <covering_{}V>; TRIG; VAL?",
                pt.cal_value.abs().max(0.0022)
            )
        } else {
            match pt.function {
                "DCV" => format!(
                    "DCV {}; NPLC {}; TARM SGL,1",
                    pt.cal_value.abs(),
                    config.nplc
                ),
                "ACV" => format!(
                    "SETACV SYNC; ACV {}; NPLC {}; TARM SGL,1",
                    pt.cal_value.abs(),
                    config.nplc
                ),
                "OHM" if pt.cal_value <= 100.0e3 => format!(
                    "OHMF {}; OCOMP ON; DELAY {:.2}; NPLC {}; TARM SGL,1",
                    pt.cal_value, config.meter_ocomp_delay_secs, config.nplc
                ),
                "OHM" => format!(
                    "OHMF {}; OCOMP OFF; DELAY -1; NPLC {}; TARM SGL,1",
                    pt.cal_value, config.nplc
                ),
                "DCI" => format!(
                    "DCI {}; NPLC {}; TARM SGL,1",
                    pt.cal_value.abs(),
                    config.nplc
                ),
                _ => format!(
                    "ACI {}; NPLC {}; TARM SGL,1",
                    pt.cal_value.abs(),
                    config.nplc
                ),
            }
        };
        steps.push(SimulatedAdjustmentStep {
            step_number: next_no,
            group: format!("{} ({})", pt.function, pt.range_token),
            title: if hv_skip {
                format!(
                    "{} {} {} (Prompt ConfirmHighVoltage gate unless HV unlocked)",
                    pt.range_token, pt.cal_value, pt.unit
                )
            } else {
                format!("Adjust {} @ {} {}", pt.range_token, pt.cal_value, pt.unit)
            },
            standard: std_name.to_string(),
            wiring: wiring.to_string(),
            soak_secs: config.global_soak_delay_secs.unwrap_or(pt.settle_secs),
            timeout_secs: io_to.max(45),
            calibrator_commands: cal_cmds,
            meter_commands: vec![meter_cmd],
            nvm_write_effect: if config.perform_adjustment {
                format!(
                    "Updates range tweak constant ({}) in EEPROM",
                    pt.range_token
                )
            } else {
                "READ-ONLY (As-Found check only; no CAL_RNG sent)".to_string()
            },
        });
        next_no += 1;
    }
    steps
}

/// Formats a plain-text report of [`SimulatedAdjustmentStep`]s for clipboard copy or audit export.
pub fn format_simulated_adjustment_plan_text(
    config: &RunConfiguration,
    steps: &[SimulatedAdjustmentStep],
) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(4096);
    let _ = writeln!(
        out,
        "Pandora Adjustment Protocol Dry-Run ({} — {:?})",
        config.calibrator_family.label(),
        config.operation_mode
    );
    let _ = writeln!(
        out,
        "Total Planned Steps: {} | Perform NVM Store: {}",
        steps.len(),
        config.perform_adjustment
    );
    let _ = writeln!(
        out,
        "------------------------------------------------------------------------"
    );
    for s in steps {
        let _ = writeln!(
            out,
            "[#{:02}] [{}] {} (Soak {:.1}s / Timeout {}s)",
            s.step_number, s.group, s.title, s.soak_secs, s.timeout_secs
        );
        let _ = writeln!(out, "  Standard & Wiring : {} | {}", s.standard, s.wiring);
        if !s.calibrator_commands.is_empty() {
            let _ = writeln!(
                out,
                "  Calibrator Cmds   : {}",
                s.calibrator_commands.join("  ->  ")
            );
        }
        if !s.meter_commands.is_empty() {
            let _ = writeln!(
                out,
                "  Meter Cmds        : {}",
                s.meter_commands.join("  ->  ")
            );
        }
        let _ = writeln!(out, "  NVM Write Effect  : {}", s.nvm_write_effect);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_export_import_csv_14_and_legacy_11_columns() {
        let pts = vec![EditableTestPoint {
            enabled: true,
            function: "ACV".to_string(),
            range_token: "AC22V".to_string(),
            value: 10.0,
            unit: "V".to_string(),
            freq_hz: 1000.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: Some(22.0),
            samples_override: Some(20),
            reject_override: Some(2),
            nplc_override: Some(50.0),
            aper_override: None,
            soak_delay_secs: Some(8.5),
            detector_override: PointDetectorChoice::Fluke5790A,
            max_retries: default_point_retries(),
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: SenseModeChoice::Auto,
            mil6010b_override: None,
            source_footprint_id: None,
            zero_null_action: Default::default(),
        }];

        let path = std::env::temp_dir().join("cal5700_test_editable_points_v066.csv");
        let out_path = export_editable_points_csv(&pts, &path).unwrap();
        let imported = import_editable_points_csv(&out_path).unwrap();

        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].samples_override, Some(20));
        assert_eq!(imported[0].dmm_range_override, Some(22.0));
        assert_eq!(imported[0].nplc_override, Some(50.0));
        assert_eq!(imported[0].soak_delay_secs, Some(8.5));
        assert_eq!(
            imported[0].detector_override,
            PointDetectorChoice::Fluke5790A
        );
        let _ = std::fs::remove_file(out_path);

        // Verify backward compatibility with legacy 11-column CSV files
        let legacy_path = std::env::temp_dir().join("cal5700_test_legacy_11col.csv");
        std::fs::write(
            &legacy_path,
            "enabled,function,label,nominal,freq_hz,range_lock_from,dmm_range,samples,reject_first,uut_spec_ppm,ref_uncert_ppm\ntrue,DCV,DC11V,10,0,default,default,12,default,default,default\n",
        )
        .unwrap();
        let leg = import_editable_points_csv(&legacy_path).unwrap();
        assert_eq!(leg.len(), 1);
        assert_eq!(leg[0].samples_override, Some(12));
        assert_eq!(leg[0].nplc_override, None);
        assert_eq!(leg[0].soak_delay_secs, None);
        assert_eq!(leg[0].detector_override, PointDetectorChoice::Auto);
        let _ = std::fs::remove_file(legacy_path);
    }

    #[test]
    fn test_truncate_to_source_digits_exact_cases() {
        // Exact user test case (#24): +5.49281895 V in [-10, +10] V limited to 5.5 digits -> +5.492800 V
        assert!((truncate_to_source_digits(5.49281895, 10.0, 5.5) - 5.4928).abs() < 1e-12);
        assert!((truncate_to_source_digits(-5.49281895, 10.0, 5.5) + 5.4928).abs() < 1e-12);
        assert!((truncate_to_source_digits(5.49281895, 10.0, 7.5) - 5.492818).abs() < 1e-12);
        assert!((truncate_to_source_digits(1.23456789, 2.2, 7.5) - 1.2345678).abs() < 1e-12);
        assert!((truncate_to_source_digits(123.456789, 220.0, 7.5) - 123.45678).abs() < 1e-12);
    }

    #[test]
    fn test_zero_point_and_relative_unit_formatting() {
        let zero_stats = SampleBurstStats::compute_with_discard_and_scale(
            0.0,
            Some(0.22),
            vec![0.42e-6, 0.38e-6, 0.40e-6, 0.40e-6],
            0,
            Some(1.0),
        );
        let zero_pt = RangePointResult {
            index: 0,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: "DC220MV".to_string(),
            point_label: "0 V (Locked DC220MV)".to_string(),
            nominal_setpoint: Some(0.0),
            nominal: 0.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            spec_ppm: 15.909, // ~3.50 uV on 220 mV
            ref_uncert_ppm: Some(1.0),
            tur: Some(4.0),
            pre_stats: zero_stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 11.4,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: "90d".to_string(),
            skipped_reason: None,
            env_temp_c: Some(23.1),
            env_rh_pct: Some(44.0),
            env_pressure_hpa: Some(1012.0),
            env_temp_std_c: Some(0.02),
            env_rh_std_pct: Some(0.1),
            env_pressure_std_hpa: Some(0.05),
            env_sample_count: 4,
            env_temp_samples_c: vec![23.08, 23.10, 23.12, 23.10],
            env_rh_samples_pct: vec![44.0, 44.1, 43.9, 44.0],
            env_pressure_samples_hpa: vec![1012.0, 1012.05, 1011.95, 1012.0],
            measured_freq_hz: None,
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        };
        assert!(zero_pt.is_zero_point());
        assert_eq!(zero_pt.human_cal_range(false), "220 mV");
        assert_eq!(
            zero_pt.chart_tick_two_lines(false),
            ("0 V".to_string(), "(220 mV)".to_string())
        );
        let err_s = zero_pt.format_error_with_unit(&zero_pt.pre_stats, false);
        let spec_s = zero_pt.format_uut_spec_with_unit(&zero_pt.pre_stats, false);
        assert!(err_s.ends_with("µV"), "expected µV, got {err_s}");
        assert!(spec_s.ends_with("µV"), "expected µV, got {spec_s}");

        // Non-zero <= 500 ppm vs > 500 ppm (#20)
        assert_eq!(
            RangePointResult::format_rel_ppm_or_pct(0.123, true, false),
            "+0.12 ppm"
        );
        assert_eq!(
            RangePointResult::format_rel_ppm_or_pct(3.5, false, false),
            "±3.50 ppm"
        );
        assert_eq!(
            RangePointResult::format_rel_ppm_or_pct(-620.0, true, false),
            "-0.0620 %"
        );
        assert_eq!(
            RangePointResult::format_rel_ppm_or_pct(1500.0, false, false),
            "±0.1500 %"
        );

        // Merge As-Found + As-Returned pairing
        let mut results = Vec::new();
        merge_point_result_for_stage(&mut results, zero_pt.clone(), CaptureStageMode::AsFound);
        assert_eq!(results.len(), 1);
        assert!(results[0].post_stats.is_none());

        let mut returned_pt = zero_pt.clone();
        returned_pt.pre_stats = SampleBurstStats::compute_with_discard_and_scale(
            0.0,
            Some(0.22),
            vec![0.05e-6, 0.04e-6, 0.06e-6, 0.05e-6],
            0,
            Some(1.0),
        );
        returned_pt.pct_of_spec_pre = 1.4;
        merge_point_result_for_stage(&mut results, returned_pt, CaptureStageMode::AsReturned);
        assert_eq!(
            results.len(),
            1,
            "As-Returned must pair onto matching As-Found row"
        );
        assert!(results[0].post_stats.is_some());
        assert!((results[0].pct_of_spec_post.unwrap() - 1.4).abs() < 1e-6);

        // Save & Load dataset round-trip (#21)
        let ds_path = std::env::temp_dir().join("pandora_test_dataset_roundtrip.json");
        let tags = InstrumentUserTags {
            calibrator: "Lab-5720A".to_string(),
            meter_3458a: "Gold-3458A".to_string(),
            meter_5790a: String::new(),
            thp_sensor: "Bench-BME280".to_string(),
            disciplined_dut_dmm: String::new(),
        };
        save_calibration_results_file(
            std::slice::from_ref(&zero_pt),
            "FLUKE,5720A,0000100,1.8",
            "HP3458A",
            &tags,
            &ds_path,
        )
        .unwrap();
        let loaded = load_calibration_results_file(&ds_path).unwrap();
        assert_eq!(loaded.results.len(), 1);
        assert_eq!(loaded.user_tags.calibrator, "Lab-5720A");
        assert!(loaded.lab_env_summary.unwrap().std_temp_c > 0.0);
        let _ = std::fs::remove_file(ds_path);
    }

    #[test]
    fn test_backfill_missing_custom_point_functions_and_profiles() {
        let mut partial = vec![EditableTestPoint {
            enabled: true,
            function: "DCV".to_string(),
            range_token: "DC11V".to_string(),
            value: 10.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: None,
            samples_override: Some(12),
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: None,
            detector_override: PointDetectorChoice::Auto,
            max_retries: default_point_retries(),
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: SenseModeChoice::Auto,
            mil6010b_override: None,
            source_footprint_id: None,
            zero_null_action: Default::default(),
        }];
        backfill_missing_custom_point_functions(
            &mut partial,
            VerificationPointProfile::ServiceManual,
        );
        assert_eq!(partial[0].samples_override, Some(12));
        assert!(partial.iter().any(|p| p.function == "OHM2W"));
        assert!(partial.iter().any(|p| p.function == "ACV"));
        assert!(
            partial.iter().filter(|p| p.function == "DCV").count() == 1,
            "Small custom subset must preserve user's exact DCV row count"
        );
        // Full factory tables INCLUDE 1 kV DCV & ACV and explicit editable GATE rows out of the box
        let full_sm = default_editable_points_for_profile(VerificationPointProfile::ServiceManual);
        assert!(full_sm
            .iter()
            .any(|p| p.function == "DCV" && p.value.abs() >= 1000.0));
        assert!(full_sm
            .iter()
            .any(|p| p.function == "ACV" && p.value.abs() >= 1000.0));
        assert!(
            full_sm.first().is_some_and(EditableTestPoint::is_gate_row),
            "Default ServiceManual protocol must begin with an explicit GATE row"
        );
        assert!(
            full_sm
                .iter()
                .filter(|p| p.is_gate_row())
                .all(|p| p.gate_before.as_deref().is_some_and(|m| !m.trim().is_empty()))
                && full_sm.iter().filter(|p| p.is_gate_row()).count() >= 5,
            "Default ServiceManual protocol must pre-populate explicit GATE rows at required wiring/safety transitions"
        );

        // Datron profiles must expose distinct point counts, OHM2W + 1 kV, and explicit GATE rows
        let datron_sm = default_editable_points_for_datron_profile(
            pandora_instruments::DatronModel::Datron4808,
            crate::datron_specs::DatronSpecInterval::Days90,
            VerificationPointProfile::ServiceManual,
            false,
        );
        let datron_al = default_editable_points_for_datron_profile(
            pandora_instruments::DatronModel::Datron4808,
            crate::datron_specs::DatronSpecInterval::Days90,
            VerificationPointProfile::Dmm3458AAligned,
            true,
        );
        assert!(datron_al.len() > datron_sm.len());
        assert!(datron_sm.iter().any(|p| p.function == "OHM2W"));
        assert!(datron_sm
            .iter()
            .any(|p| p.function == "DCV" && p.value == 1000.0));
        assert!(datron_sm
            .first()
            .is_some_and(EditableTestPoint::is_gate_row));
        assert!(datron_al
            .first()
            .is_some_and(EditableTestPoint::is_gate_row));

        // Granular 5790A table covers all 13 5790A voltage ranges (2.2 mV .. 1000 V) with explicit GATE rows
        let gran = default_editable_points_for_5790a_ac(false, CalibratorFamily::Fluke5720A, false);
        assert!(
            !gran.iter().any(|p| p.function == "ACV"
                && p.value > 220.0
                && (p.freq_hz < 50.0 || p.freq_hz > 1_000.0)),
            "Without 5725A, 600V/1000V ACV points outside 50 Hz..1 kHz must be excluded"
        );
        let gran_boost =
            default_editable_points_for_5790a_ac(false, CalibratorFamily::Fluke5720A, true);
        assert!(
            gran_boost.iter().any(|p| p.function == "ACV"
                && (p.value - 1000.0).abs() < 1e-6
                && (p.freq_hz - 30_000.0).abs() < 1e-3),
            "With 5725A attached, 1000 V @ 30 kHz must be included"
        );
        assert!(
            gran_boost.iter().any(|p| p.function == "ACV"
                && (p.value - 600.0).abs() < 1e-6
                && (p.freq_hz - 50_000.0).abs() < 1e-3),
            "With 5725A attached, 600 V @ 50 kHz must be included"
        );
        assert!(gran.first().is_some_and(EditableTestPoint::is_gate_row));
        for r_v in [
            0.0022, 0.007, 0.022, 0.070, 0.220, 0.700, 2.2, 7.0, 22.0, 70.0, 220.0, 700.0, 1000.0,
        ] {
            assert!(
                gran.iter().any(|p| {
                    p.function == "ACV"
                        && p.dmm_range_override
                            .map(|ov| (ov - r_v).abs() < 1e-6)
                            .unwrap_or(false)
                }),
                "Missing granular 5790A ACV range {r_v} V"
            );
        }

        // Simulated adjustment dry-run works without unlock password across Fluke, Datron, and 3458A
        let mut cfg = RunConfiguration {
            operation_mode: OperationMode::ArtifactAdjustment57xx,
            ..Default::default()
        };
        assert!(!simulate_adjustment_plan(&cfg).is_empty());
        cfg.calibrator_family = CalibratorFamily::Datron4808;
        assert!(!simulate_adjustment_plan(&cfg).is_empty());
        cfg.operation_mode = OperationMode::ArtifactAdjustment3458A;
        assert!(!simulate_adjustment_plan(&cfg).is_empty());
    }

    #[test]
    fn test_ac_flatness_grid_and_relative_metrics() {
        let mut cfg = AcFlatnessSweepConfig {
            amp_start: 1.0,
            amp_stop: 3.0,
            amp_step: 1.0,
            freq_start_hz: 100.0,
            freq_stop_hz: 10_000.0,
            freq_step_hz: 1000.0,
            ref_freq_hz: 1000.0,
            ..Default::default()
        };
        assert_eq!(cfg.generate_amplitudes(), vec![1.0, 2.0, 3.0]);
        cfg.freq_scale = AcFlatnessFreqScale::Logarithmic;
        cfg.freq_log_points = 5;
        let log_f = cfg.planned_frequencies_hz();
        assert_eq!(log_f.len(), 5);
        assert!((log_f[0] - 100.0).abs() < 0.2);
        assert!((log_f[2] - 1000.0).abs() < 0.2);
        assert!((log_f[4] - 10_000.0).abs() < 0.2);
    }

    #[test]
    fn test_io_timeout_supports_u32_max_ms_and_1000ms_floor() {
        let mut cfg = RunConfiguration::default();
        assert_eq!(cfg.effective_io_timeout_ms(), 15_000);
        assert_eq!(cfg.io_timeout(), std::time::Duration::from_secs(15));

        cfg.io_timeout_ms = Some(u32::MAX);
        assert_eq!(cfg.effective_io_timeout_ms(), u32::MAX);
        assert_eq!(
            cfg.io_timeout(),
            std::time::Duration::from_millis(4_294_967_295)
        );

        cfg.io_timeout_ms = Some(150);
        assert_eq!(cfg.effective_io_timeout_ms(), 1_000);
        assert_eq!(cfg.io_timeout(), std::time::Duration::from_secs(1));

        cfg.io_timeout_ms = None;
        cfg.io_timeout_secs = 600;
        assert_eq!(cfg.effective_io_timeout_ms(), 600_000);
        let steps = simulate_adjustment_plan(&cfg);
        assert_eq!(steps[0].timeout_secs, 600);

        cfg.io_timeout_secs = 10_000_000;
        assert_eq!(cfg.effective_io_timeout_ms(), u32::MAX);
    }

    #[test]
    fn test_5790a_dfilt_enums_and_alternate_acv_matrix() {
        assert_eq!(Meter5790ADfiltMode::Auto.scpi_token(), None);
        assert_eq!(Meter5790ADfiltMode::Auto.as_option_str(), "AUTO");
        assert_eq!(Meter5790ADfiltMode::Slow.scpi_token(), Some("SLOW"));
        assert_eq!(Meter5790ADfiltRestart::Auto.scpi_token(), None);
        assert_eq!(Meter5790ADfiltRestart::Auto.as_option_str(), "MEDIUM");
        assert_eq!(Meter5790ADfiltRestart::Fine.scpi_token(), Some("FINE"));

        assert_eq!(VerificationPointProfile::ALL.len(), 4);
        assert_eq!(VerificationPointProfile::Fluke5790AAcv.label(), "5790A ACV");
        assert_eq!(F5790_ACV_FREQS.len(), 27);
        assert_eq!(F5790_ACV_AMPS.len(), 46);
        assert_eq!(F5790_ACV_RANGES.len(), 46);

        // 1. Standalone Fluke 5720A (no 5725A)
        let standalone =
            fluke_5790a_alternate_acv_points(CalibratorFamily::Fluke5720A, false, true);
        assert!(!standalone.is_empty());
        for pt in &standalone {
            assert_eq!(pt.function, "ACV");
            assert_eq!(pt.detector_override, PointDetectorChoice::Fluke5790A);
            let rng = pt.dmm_range_override.expect("locked 5790A range");
            assert!(
                F5790_ACV_AMPS
                    .iter()
                    .zip(F5790_ACV_RANGES.iter())
                    .any(|(&a, &r)| (a - pt.value).abs() < 1e-12 && (r - rng).abs() < 1e-12),
                "Unpaired (amp={}, rng={}) row",
                pt.value,
                rng
            );
            assert!(pt.value * pt.freq_hz <= 1.0e8 + 1e-3);
            if rng >= 700.0 {
                assert!(pt.freq_hz <= 100_000.0);
            } else if rng >= 220.0 {
                assert!(pt.freq_hz <= 500_000.0);
            }
            if pt.value > 22.0 && pt.value <= 220.0 {
                assert!(pt.value * pt.freq_hz <= 2.2e7 + 1e-3);
            } else if pt.value > 220.0 {
                assert!(
                    (pt.value <= 250.0 && (15.0..=1_000.0).contains(&pt.freq_hz))
                        || (pt.value <= 1100.0 && (50.0..=1_000.0).contains(&pt.freq_hz))
                );
            }
        }
        // Check exact boundary inclusions/exclusions on standalone 5720A
        assert!(standalone
            .iter()
            .any(|p| (p.value - 100.0).abs() < 1e-9 && (p.freq_hz - 200e3).abs() < 1e-3));
        assert!(!standalone
            .iter()
            .any(|p| (p.value - 100.0).abs() < 1e-9 && p.freq_hz >= 300e3));
        assert!(!standalone
            .iter()
            .any(|p| (p.value - 300.0).abs() < 1e-9 && p.freq_hz < 50.0));
        assert!(standalone
            .iter()
            .any(|p| (p.value - 1000.0).abs() < 1e-9 && (p.freq_hz - 1_000.0).abs() < 1e-3));
        assert!(!standalone
            .iter()
            .any(|p| (p.value - 1000.0).abs() < 1e-9 && p.freq_hz > 1_000.0));
        // 60 V is emitted on both 70 V (<= 1 MHz, capped by 2.2e7 V*Hz -> 300 kHz) and 220 V (<= 500 kHz)
        assert!(standalone.iter().any(|p| {
            (p.value - 60.0).abs() < 1e-9
                && p.dmm_range_override == Some(70.0)
                && (p.freq_hz - 300e3).abs() < 1e-3
        }));
        assert!(standalone.iter().any(|p| {
            (p.value - 60.0).abs() < 1e-9
                && p.dmm_range_override == Some(220.0)
                && (p.freq_hz - 300e3).abs() < 1e-3
        }));

        // 2. Fluke 5720A + 5725A Amplifier: 750 V up to 100 kHz, 1000 V up to 30 kHz
        let boosted = fluke_5790a_alternate_acv_points(CalibratorFamily::Fluke5720A, true, true);
        assert!(boosted
            .iter()
            .any(|p| (p.value - 1000.0).abs() < 1e-9 && (p.freq_hz - 30e3).abs() < 1e-3));
        assert!(!boosted
            .iter()
            .any(|p| (p.value - 1000.0).abs() < 1e-9 && p.freq_hz > 30e3));
        assert!(boosted
            .iter()
            .any(|p| (p.value - 750.0).abs() < 1e-9 && (p.freq_hz - 100e3).abs() < 1e-3));
        assert!(!boosted
            .iter()
            .any(|p| (p.value - 750.0).abs() < 1e-9 && p.freq_hz > 100e3));

        // 3. Datron 4708/4808 canonical 1069-point 5790A ACV protocol (R2..R8, 1 mV..1000 V)
        let datron_pts =
            fluke_5790a_alternate_acv_points(CalibratorFamily::Datron4808, false, true);
        let datron_gran =
            fluke_5790a_granular_acv_points(true, CalibratorFamily::Datron4808, false);
        assert_eq!(datron_pts.len(), 1069);
        assert_eq!(datron_gran.len(), 1069);
        assert!(datron_pts.iter().all(|p| p.range_token.starts_with('R')));
        assert_eq!(
            datron_pts.iter().filter(|p| p.range_token == "R2").count(),
            27
        );
        assert_eq!(
            datron_pts.iter().filter(|p| p.range_token == "R8").count(),
            161
        );
        assert!(datron_pts
            .iter()
            .any(|p| p.range_token == "R2" && (p.value - 0.001).abs() < 1e-12));
        assert!(datron_pts
            .iter()
            .any(|p| (p.value - 10.0).abs() < 1e-9 && (p.freq_hz - 1e6).abs() < 1e-3));
        assert!(datron_pts
            .iter()
            .any(|p| (p.value - 200.0).abs() < 1e-9 && (p.freq_hz - 30e3).abs() < 1e-3));
        assert!(!datron_pts
            .iter()
            .any(|p| p.value >= 200.0 && p.freq_hz > 30e3));
        assert!(!datron_pts
            .iter()
            .any(|p| p.value >= 600.0 && p.freq_hz < 40.0));
    }

    #[test]
    fn dont_stop_on_faults_is_session_only_and_max_retries_defaults_to_two() {
        let mut cfg = RunConfiguration::default();
        assert!(!cfg.dont_stop_on_faults);
        cfg.dont_stop_on_faults = true;
        let json = serde_json::to_string(&cfg).expect("serialize RunConfiguration");
        assert!(
            !json.contains("dont_stop_on_faults"),
            "dont_stop_on_faults must be skipped during serialization"
        );
        let reloaded: RunConfiguration =
            serde_json::from_str(&json).expect("deserialize RunConfiguration");
        assert!(
            !reloaded.dont_stop_on_faults,
            "dont_stop_on_faults must always default to false on launch"
        );

        // Legacy EditableTestPoint JSON without `max_retries` must default to 2 retries.
        let legacy_pt_json = r#"{
            "enabled": true,
            "function": "ACV",
            "range_token": "AC2.2mV",
            "value": 0.001,
            "unit": "V",
            "freq_hz": 700000.0
        }"#;
        let pt: EditableTestPoint =
            serde_json::from_str(legacy_pt_json).expect("deserialize legacy EditableTestPoint");
        assert_eq!(pt.max_retries, 2);
    }

    #[test]
    fn max_retries_from_a_file_is_held_to_the_sequencer_limit() {
        let json = |retries: &str| {
            format!(
                r#"{{"enabled": true, "function": "ACV", "range_token": "AC2.2mV",
                "value": 0.001, "unit": "V", "freq_hz": 1000.0, "max_retries": {retries}}}"#
            )
        };
        let load = |retries: &str| {
            serde_json::from_str::<EditableTestPoint>(&json(retries))
                .expect("deserialize EditableTestPoint")
                .max_retries
        };
        assert_eq!(load("1000000"), MAX_POINT_RETRIES);
        assert_eq!(load("11"), MAX_POINT_RETRIES);
        assert_eq!(load("10"), 10);
        assert_eq!(load("0"), 0);
        assert_eq!(load("4"), 4);
    }

    fn keyed_point(function: &str, range: &str, target: f64, freq_hz: f64) -> RangePointResult {
        let stats = SampleBurstStats::compute_with_discard_and_scale(
            target,
            Some(0.22),
            vec![0.42e-6, 0.38e-6, 0.40e-6, 0.40e-6],
            0,
            Some(1.0),
        );
        RangePointResult {
            index: 0,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: function.to_string(),
            range_token: range.to_string(),
            point_label: String::new(),
            nominal_setpoint: Some(target),
            nominal: target,
            unit: "V".to_string(),
            freq_hz,
            spec_ppm: 10.0,
            ref_uncert_ppm: Some(1.0),
            tur: Some(4.0),
            pre_stats: stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 10.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: String::new(),
            skipped_reason: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 0,
            env_temp_samples_c: Vec::new(),
            env_rh_samples_pct: Vec::new(),
            env_pressure_samples_hpa: Vec::new(),
            measured_freq_hz: None,
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        }
    }

    #[test]
    fn record_keys_are_unique_for_duplicated_points() {
        let p = keyed_point("DCV", "DC11V", 10.0, 0.0);
        let rows = vec![
            p.clone(),
            keyed_point("DCV", "DC11V", 5.0, 0.0),
            p.clone(),
            p.clone(),
        ];
        let keys = record_key_parts(&rows);
        let unique: std::collections::HashSet<_> = keys.iter().collect();
        assert_eq!(unique.len(), rows.len());
        assert_eq!(keys[0].ordinal, 0);
        assert_eq!(keys[2].ordinal, 1);
        assert_eq!(keys[3].ordinal, 2);
        assert_eq!(keys[1].ordinal, 0);
        assert_eq!(keys[0].point, keys[2].point);
    }

    #[test]
    fn record_keys_ignore_case_whitespace_and_merge_tolerances() {
        let a = keyed_point("DCV", "DC11V", 10.0, 1000.0);
        let mut b = keyed_point(" dcv ", "dc11v ", 10.0 * (1.0 + 5e-7), 1000.0005);
        b.index = 7;
        let keys = record_key_parts(&[a, b]);
        assert_eq!(keys[0].point, keys[1].point);
        assert_eq!(keys[1].ordinal, 1);
        // Outside the tolerance they are different points.
        let far = keyed_point("DCV", "DC11V", 10.001, 1000.0);
        let keys = record_key_parts(&[keyed_point("DCV", "DC11V", 10.0, 1000.0), far]);
        assert_ne!(keys[0].point, keys[1].point);
        assert_eq!(keys[1].ordinal, 0);
    }

    #[test]
    fn record_keys_use_the_setpoint_not_the_actual_output() {
        let mut a = keyed_point("DCV", "DC11V", 10.0, 0.0);
        a.nominal = 10.0000123;
        let b = keyed_point("DCV", "DC11V", 10.0, 0.0);
        let keys = record_key_parts(&[a, b]);
        assert_eq!(keys[0].point, keys[1].point);
    }

    #[test]
    fn record_keys_are_unchanged_by_appending() {
        let mut rows = vec![
            keyed_point("DCV", "DC11V", 10.0, 0.0),
            keyed_point("DCV", "DC11V", 10.0, 0.0),
            keyed_point("ACV", "AC2V", 1.0, 1000.0),
        ];
        let before = record_key_parts(&rows);
        rows.push(keyed_point("DCV", "DC11V", 10.0, 0.0));
        rows.push(keyed_point("OHMS", "R10K", 1e4, 0.0));
        let after = record_key_parts(&rows);
        assert_eq!(before[..], after[..before.len()]);
    }

    #[test]
    fn record_keys_are_unchanged_by_renumbering_index() {
        let mut rows = vec![
            keyed_point("DCV", "DC11V", 10.0, 0.0),
            keyed_point("DCV", "DC11V", 10.0, 0.0),
        ];
        let before = record_key_parts(&rows);
        for (i, r) in rows.iter_mut().enumerate() {
            r.index = 100 + i;
        }
        assert_eq!(before, record_key_parts(&rows));
    }

    #[test]
    fn record_keys_are_unchanged_by_an_as_returned_merge() {
        let mut rows = Vec::new();
        for t in [1.0, 10.0, 100.0] {
            merge_point_result_for_stage(
                &mut rows,
                keyed_point("DCV", "DC110V", t, 0.0),
                CaptureStageMode::AsFound,
            );
        }
        let before = record_key_parts(&rows);
        let mut returned = keyed_point("DCV", "DC110V", 10.0, 0.0);
        returned.completed_at = Utc::now() + chrono::Duration::seconds(60);
        returned.nominal = 10.000001;
        merge_point_result_for_stage(&mut rows, returned, CaptureStageMode::AsReturned);
        assert_eq!(rows.len(), 3, "the As-Returned result merged into a row");
        assert!(rows[1].post_stats.is_some());
        assert_eq!(before, record_key_parts(&rows));
    }

    #[test]
    fn point_id_is_stable_and_ignores_row_number_case_and_spacing() {
        let a = point_id_for("DCV", "DC11V", 10.0, 0.0);
        assert_eq!(a, point_id_for(" dcv ", "DC 11V", 10.0, 0.0));
        assert_eq!(a, "DCV_RDC11V_1e1_0.000HZ");
        assert_ne!(a, point_id_for("DCV", "DC11V", 10.0, 1000.0));
        assert_ne!(a, point_id_for("DCV", "DC11V", -10.0, 0.0));
        let mut r1 = keyed_point("DCV", "DC11V", 10.0, 0.0);
        let mut r2 = r1.clone();
        r1.index = 3;
        r2.index = 40;
        assert_eq!(r1.effective_point_id(), r2.effective_point_id());
        r1.point_id = "STORED".into();
        assert_eq!(r1.effective_point_id(), "STORED");
    }

    #[test]
    fn new_record_fields_round_trip_and_old_json_still_loads() {
        let mut r = keyed_point("ACV", "AC2V", 1.0, 1000.0);
        r.point_id = point_id_for("ACV", "AC2V", 1.0, 1000.0);
        r.readback_at = Some(Utc::now());
        r.failed_attempts = vec![FailedAttempt {
            attempt: 1,
            failed_at: Utc::now(),
            reason: "timeout".into(),
        }];
        let json = serde_json::to_string(&r).unwrap();
        let back: RangePointResult = serde_json::from_str(&json).unwrap();
        assert_eq!(back.point_id, r.point_id);
        assert_eq!(back.readback_at, r.readback_at);
        assert_eq!(back.failed_attempts, r.failed_attempts);

        // A file from before these fields existed.
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let o = v.as_object_mut().unwrap();
        for k in ["point_id", "readback_at", "failed_attempts"] {
            assert!(o.remove(k).is_some(), "{k}");
        }
        let old: RangePointResult = serde_json::from_value(v).unwrap();
        assert!(old.point_id.is_empty());
        assert_eq!(old.readback_at, None);
        assert!(old.failed_attempts.is_empty());
        assert_eq!(old.effective_point_id(), r.point_id);
        // Empty failed attempts are not written.
        assert!(!serde_json::to_string(&old)
            .unwrap()
            .contains("failed_attempts"));
    }

    #[test]
    fn superseded_detail_lists_earlier_runs_with_time_and_run_id() {
        let mut rows = Vec::new();
        let mut found = keyed_point("DCV", "DC11V", 10.0, 0.0);
        found.run_id = Some("run-a".into());
        merge_point_result_for_stage(&mut rows, found, CaptureStageMode::AsFound);
        assert_eq!(rows[0].superseded_detail(), None);
        for run in ["run-b", "run-c"] {
            let mut ret = keyed_point("DCV", "DC11V", 10.0, 0.0);
            ret.run_id = Some(run.into());
            ret.attempt = Some(1);
            merge_point_result_for_stage(&mut rows, ret, CaptureStageMode::AsReturned);
        }
        assert_eq!(rows.len(), 1);
        // The first As-Returned filled the empty slot; only the second replaced anything.
        assert_eq!(rows[0].superseded_post.len(), 1);
        let d = rows[0].superseded_detail().expect("detail");
        assert!(d.contains("run run-b try 1"), "{d}");
        assert!(!d.contains("run-c"), "{d}");
        assert!(d.contains("UTC"), "{d}");
    }

    #[test]
    fn record_keys_separate_runs_and_attempts_and_serve_old_files() {
        let mut a = keyed_point("DCV", "DC11V", 10.0, 0.0);
        let mut b = a.clone();
        a.run_id = Some("run-1".into());
        b.run_id = Some("run-2".into());
        let mut c = a.clone();
        c.attempt = Some(2);
        let old1 = keyed_point("DCV", "DC11V", 10.0, 0.0);
        let old2 = keyed_point("DCV", "DC11V", 10.0, 0.0);
        let keys = record_key_parts(&[a, b, c, old1, old2]);
        let unique: std::collections::HashSet<_> = keys.iter().collect();
        assert_eq!(unique.len(), 5);
        assert_eq!(keys[3].run, None);
        assert_eq!(keys[3].ordinal, 0);
        assert_eq!(keys[4].ordinal, 1);
        // Same input, same keys.
        assert_eq!(
            keys[3..],
            record_key_parts(&[
                keyed_point("DCV", "DC11V", 10.0, 0.0),
                keyed_point("DCV", "DC11V", 10.0, 0.0),
            ])[..]
        );
    }

    #[test]
    fn stage_grade_never_in_limit_past_spec_and_verdict_follows_ilac_g8_guardband() {
        let mut pt = keyed_point("DCV", "DC11V", 10.0, 0.0);
        pt.spec_ppm = 10.0;

        // Deviation > spec_ppm must NEVER receive an in-limit grade (Good, Pass, Weak),
        // regardless of uncertainty magnitude or sign.
        for u in [1.0_f64, 2.5, 5.0, 9.9, 10.0, 15.0] {
            for sign in [1.0_f64, -1.0] {
                let mut st = pt.pre_stats.clone();
                st.mean_ppm = sign * 10.000_01;
                st.trimmed_mean_ppm = st.mean_ppm;
                st.full_meas_uncert_ppm = Some(u);
                let grade = pt.stage_grade_by_total_uncert(&st);
                assert!(
                    matches!(grade, SpecGrade::Fail | SpecGrade::Bad),
                    "expected Fail/Bad for err={} with U={u}, got {grade:?}",
                    st.mean_ppm
                );
            }
        }

        // Verdict is evaluated against RSS-combined Total Uncertainty (|En| <= 1.0),
        // even when TUR <= 1:1 (u >= spec), without producing IndeterminateLowTur.
        for u in [2.5_f64, 10.0, 15.0] {
            let total_u = 10.0_f64.hypot(u);
            let mut st = pt.pre_stats.clone();
            st.full_meas_uncert_ppm = Some(u);
            st.mean_ppm = total_u - 0.01;
            st.trimmed_mean_ppm = st.mean_ppm;
            assert_eq!(
                pt.stage_verdict(&st),
                crate::ConformanceVerdict::Pass,
                "expected Pass for T=10, U={u}, total_u={total_u}, err={}",
                st.mean_ppm
            );
            st.mean_ppm = total_u + 0.01;
            st.trimmed_mean_ppm = st.mean_ppm;
            assert_eq!(
                pt.stage_verdict(&st),
                crate::ConformanceVerdict::Fail,
                "expected Fail for T=10, U={u}, total_u={total_u}, err={}",
                st.mean_ppm
            );
        }
    }

    #[test]
    fn non_positive_flatness_gain_is_nan_and_exports_blank_not_minus_360_db() {
        assert!(flatness_gain_db(0.0).is_nan());
        assert!(flatness_gain_db(-0.5).is_nan());
        assert!(flatness_gain_db(f64::NAN).is_nan());
        assert!((flatness_gain_db(1.0) - 0.0).abs() < 1e-12);

        let mut recs = vec![
            AcFlatnessPointRecord {
                point_index: 0,
                amp_index: 0,
                freq_index: 0,
                completed_at: Utc::now(),
                function: "ACV".into(),
                range_token: "AC2.2V".into(),
                programmed_amplitude: 1.0,
                unit: "V".into(),
                programmed_freq_hz: 1000.0,
                measured_freq_hz: Some(1000.0),
                measured_mean: 1.0,
                measured_median: 1.0,
                abs_error: 0.0,
                error_ppm: 0.0,
                error_pct: 0.0,
                error_db: 0.0,
                flatness_vs_ref_ppm: None,
                stdev_ppm: 0.1,
                ref_uncert_ppm: None,
                uut_spec_ppm: None,
                pct_of_spec: None,
                kept_samples: 5,
                discarded_samples: 0,
                meter_temp_c: None,
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                is_reference_point: true,
                raw_readings: Vec::new(),
                discarded_readings: Vec::new(),
                annotation: None,
                tur: None,
                grade: None,
                spec_source: None,
                capture_context: None,
            },
            AcFlatnessPointRecord {
                point_index: 1,
                amp_index: 0,
                freq_index: 1,
                completed_at: Utc::now(),
                function: "ACV".into(),
                range_token: "AC2.2V".into(),
                programmed_amplitude: 1.0,
                unit: "V".into(),
                programmed_freq_hz: 10_000.0,
                measured_freq_hz: Some(10_000.0),
                measured_mean: 0.0,
                measured_median: 0.0,
                abs_error: -1.0,
                error_ppm: -1e6,
                error_pct: -100.0,
                error_db: -360.0,
                flatness_vs_ref_ppm: None,
                stdev_ppm: 0.0,
                ref_uncert_ppm: None,
                uut_spec_ppm: None,
                pct_of_spec: None,
                kept_samples: 5,
                discarded_samples: 0,
                meter_temp_c: None,
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                is_reference_point: false,
                raw_readings: Vec::new(),
                discarded_readings: Vec::new(),
                annotation: None,
                tur: None,
                grade: None,
                spec_source: None,
                capture_context: None,
            },
        ];
        recompute_ac_flatness_relative_metrics(&mut recs, 1000.0);
        assert!(recs[0].error_db.is_finite());
        assert!(recs[0].flatness_vs_ref_ppm.is_some());
        assert!(recs[1].error_db.is_nan());
        assert!(recs[1].flatness_vs_ref_ppm.is_none());

        // Negative measured_mean (inverted gain) must also yield None ppm and NaN dB
        recs[1].measured_mean = -0.99998;
        recompute_ac_flatness_relative_metrics(&mut recs, 1000.0);
        assert!(recs[1].error_db.is_nan());
        assert!(recs[1].flatness_vs_ref_ppm.is_none());
        assert!(flatness_gain_ppm(0.0).is_none());
        assert!(flatness_gain_ppm(-0.99998).is_none());
        assert!(flatness_gain_ppm(f64::NAN).is_none());
        assert!((flatness_gain_ppm(1.0).unwrap() - 0.0).abs() < 1e-12);

        let tmp = std::env::temp_dir().join("pandora_flatness_nan_export_test.csv");
        export_ac_flatness_records(&recs, &tmp, false).unwrap();
        let csv = std::fs::read_to_string(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert!(!csv.contains("-360"));
        assert!(!csv.contains("NaN"));
    }

    #[test]
    fn format_rel_ppm_or_pct_never_prints_negative_zero() {
        assert_eq!(
            RangePointResult::format_rel_ppm_or_pct(-0.0, true, false),
            "+0.00 ppm"
        );
        assert_eq!(
            RangePointResult::format_rel_ppm_or_pct(-0.001, true, false),
            "+0.00 ppm"
        );
    }

    #[test]
    fn clean_test_point_uses_actual_function_for_locked_datron_ranges() {
        let mut r = RangePointResult {
            index: 0,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "OHM".to_string(),
            range_token: "R2".to_string(),
            point_label: "0 OHM (Locked R2)".to_string(),
            nominal_setpoint: Some(0.0),
            nominal: 0.0,
            unit: "OHM".to_string(),
            freq_hz: 0.0,
            spec_ppm: 10.0,
            ref_uncert_ppm: None,
            tur: None,
            pre_stats: SampleBurstStats::compute_with_discard(0.0, vec![0.0], 0, None),
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Pass,
            post_grade: None,
            pct_of_spec_pre: 0.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: String::new(),
            skipped_reason: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 0,
            env_temp_samples_c: Vec::new(),
            env_rh_samples_pct: Vec::new(),
            env_pressure_samples_hpa: Vec::new(),
            measured_freq_hz: None,
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        };
        assert_eq!(r.clean_test_point(false), "0 Ω (10 Ω)");
        assert_eq!(r.clean_test_point(true), "0 Ohm (10 Ω)");

        r.function = "DCI".to_string();
        r.unit = "A".to_string();
        r.range_token = "R2".to_string();
        r.point_label = "0 A (Locked R2)".to_string();
        assert_eq!(r.clean_test_point(false), "0 A (1 mA)");
    }

    #[test]
    fn primary_dmm_direct_envelope_reflects_active_meter_capabilities() {
        use pandora_instruments::CalFunction;
        // Datron 1281 supports 1000 V RMS ACV up to 2e7 V*Hz (20 kHz), and direct DCI/ACI is
        // capped at 1.05 A (protecting rear-panel F1.6A H fast-acting current fuse F2; >1.05 A
        // such as 1.9 A requires an external current shunt).
        assert!(PrimaryReferenceDmm::Datron1281.supports_direct_point(
            CalFunction::AcVolts,
            1000.0,
            Some(20_000.0)
        ));
        assert!(!PrimaryReferenceDmm::Datron1281.supports_direct_point(
            CalFunction::AcVolts,
            1000.0,
            Some(50_000.0)
        ));
        assert!(PrimaryReferenceDmm::Datron1281.supports_direct_point(
            CalFunction::DcCurrent,
            1.0,
            None
        ));
        assert!(PrimaryReferenceDmm::Datron1281.supports_direct_point(
            CalFunction::AcCurrent,
            1.0,
            Some(1_000.0)
        ));
        assert!(!PrimaryReferenceDmm::Datron1281.supports_direct_point(
            CalFunction::DcCurrent,
            1.9,
            None
        ));
        assert!(!PrimaryReferenceDmm::Datron1281.supports_direct_point(
            CalFunction::AcCurrent,
            1.9,
            Some(1_000.0)
        ));
        assert!(!PrimaryReferenceDmm::Hp3458A.supports_direct_point(
            CalFunction::DcCurrent,
            1.9,
            None
        ));

        // HP 3458A is capped at 700 V RMS ACV direct
        assert!(!PrimaryReferenceDmm::Hp3458A.supports_direct_point(
            CalFunction::AcVolts,
            1000.0,
            Some(1_000.0)
        ));
        assert!(PrimaryReferenceDmm::Hp3458A.supports_direct_point(
            CalFunction::AcVolts,
            700.0,
            Some(1_000.0)
        ));

        // 0 V (Locked R8) stays in HV wiring stage
        let mut pt = EditableTestPoint::new_gate("");
        pt.function = "DCV".to_string();
        pt.range_token = "R8".to_string();
        pt.value = 0.0;
        pt.unit = "V".to_string();
        pt.gate_before = None;
        assert_eq!(
            ProtocolWiringStage::for_point(&pt),
            Some(ProtocolWiringStage::Voltage2WHv)
        );
    }

    #[test]
    fn simulate_adjustment_plan_adapts_to_datron1281_and_other_dmms() {
        let mut cfg = RunConfiguration {
            operation_mode: OperationMode::ArtifactAdjustment3458A,
            primary_dmm: PrimaryReferenceDmm::Datron1281,
            ..Default::default()
        };
        cfg.artifact_datron1281.run_selfcal_before = true;
        cfg.artifact_datron1281.cal_100_ohm_enabled = true;
        cfg.artifact_datron1281.cal_acv_10v_enabled = true;
        cfg.artifact_datron1281.run_source_cal = true;

        let steps = simulate_adjustment_plan(&cfg);
        assert!(steps.len() >= 10);
        assert!(steps
            .iter()
            .any(|s| s.meter_commands.iter().any(|c| c == "*CAL?")));
        assert!(steps
            .iter()
            .any(|s| s.meter_commands.iter().any(|c| c == "CAL?")));
        assert!(steps.iter().any(|s| s
            .meter_commands
            .iter()
            .any(|c| c.starts_with("CAL? -1.000000000E1"))));
        assert!(steps
            .iter()
            .any(|s| s.meter_commands.iter().any(|c| c.contains("TFER_ON"))));
        assert!(steps
            .iter()
            .any(|s| s.meter_commands.iter().any(|c| c == "SRCE_CAL?")));
        assert!(steps.iter().any(|s| s
            .meter_commands
            .iter()
            .any(|c| c == "ENBCAL EXTNL,<PASSNUMBER>")));
        assert!(steps
            .iter()
            .any(|s| s.meter_commands.iter().any(|c| c == "EXITCAL")));
        assert!(steps.iter().all(|s| !s.group.contains("3458A")));

        // All other supported Reference DMMs generate full instrument-specific multi-step plans
        for dmm in PrimaryReferenceDmm::ALL {
            if matches!(
                dmm,
                PrimaryReferenceDmm::Hp3458A | PrimaryReferenceDmm::Datron1281
            ) {
                continue;
            }
            cfg.primary_dmm = dmm;
            let plan = simulate_adjustment_plan(&cfg);
            assert!(
                plan.len() >= 3,
                "Expected multi-step adjustment plan for {}",
                dmm.label()
            );
            assert!(plan[0].title.contains(dmm.label()));
            assert!(plan.iter().all(|s| !s.group.contains("3458A")));
        }
    }

    #[test]
    fn ohm_dcc_default_points_cover_1_ohm_to_19_kohm_without_short() {
        let fluke_pts = default_editable_points_for_ohm_dcc(false);
        assert_eq!(fluke_pts.len(), 10);
        assert_eq!(fluke_pts.first().unwrap().value, 1.0);
        assert_eq!(fluke_pts.last().unwrap().value, 19_000.0);
        for p in &fluke_pts {
            assert_eq!(p.function, "OHM-DCC");
            assert_eq!(p.unit, "OHM");
            assert!(p.value >= 1.0 && p.value <= 19_000.0);
            assert_eq!(p.detector_override, PointDetectorChoice::Mil6010bDcc);
            assert_eq!(p.sense_mode, SenseModeChoice::FourWire);
        }

        let datron_pts = default_editable_points_for_ohm_dcc(true);
        assert_eq!(datron_pts.len(), 4);
        assert_eq!(datron_pts[0].range_token, "R2");
        assert_eq!(datron_pts[0].value, 10.0);
        assert_eq!(datron_pts[3].range_token, "R5");
        assert_eq!(datron_pts[3].value, 10_000.0);

        let mut combined = Vec::new();
        backfill_ohm_dcc_points(&mut combined, false);
        assert_eq!(combined.len(), 10);
        backfill_ohm_dcc_points(&mut combined, false);
        assert_eq!(combined.len(), 10, "backfill must be idempotent");
    }

    #[test]
    fn datron_1281_special_internal_and_4950_certified_dry_run_previews_match_oem_syntax() {
        // 1. Datron 1281 Special Internal Calibration preview
        let mut cfg_1281 = RunConfiguration {
            operation_mode: OperationMode::ArtifactAdjustment3458A,
            primary_dmm: PrimaryReferenceDmm::Datron1281,
            ..Default::default()
        };
        cfg_1281.artifact_datron1281.run_special_internal = true;
        cfg_1281.artifact_datron1281.special_chse_adc = true;
        cfg_1281.artifact_datron1281.special_line_freq_hz = Some(50);
        let plan_1281 = simulate_adjustment_plan(&cfg_1281);
        let cmds_1281: Vec<String> = plan_1281
            .iter()
            .flat_map(|s| s.meter_commands.iter().cloned())
            .collect();
        assert!(cmds_1281.iter().any(|c| c.starts_with("ENBCAL SPECIAL")));
        assert!(cmds_1281.iter().any(|c| c == "LINEF 50"));
        assert!(cmds_1281.iter().any(|c| c == "CHSE? ADC"));

        // 2. Wavetek / Datron 4950 Certified Calibration preview
        let mut cfg_4950 = RunConfiguration {
            operation_mode: OperationMode::ArtifactAdjustment3458A,
            primary_dmm: PrimaryReferenceDmm::Datron4950,
            ..Default::default()
        };
        cfg_4950.artifact_datron4950.characterize_2w_lead = true;
        cfg_4950.artifact_datron4950.run_freq_cal = true;
        let plan_4950 = simulate_adjustment_plan(&cfg_4950);
        let cmds_4950: Vec<String> = plan_4950
            .iter()
            .flat_map(|s| s.meter_commands.iter().cloned())
            .collect();
        assert!(cmds_4950.iter().any(|c| c == "ENBCAL CERTIFIED"));
        assert!(cmds_4950.iter().any(|c| c == "CERT_AMB DEG23C"));
        assert!(cmds_4950.iter().any(|c| c == "CHSE? LEAD"));
        assert!(cmds_4950.iter().any(|c| c.starts_with("CAL_FREQ?")));
        assert!(cmds_4950.iter().any(|c| c == "EXIT DATE"));
        assert!(cmds_4950.iter().any(|c| c == "CORRECTN CERTIFIED"));
        // Verify zero 1281-only commands leak into 4950 preview
        assert!(!cmds_4950.iter().any(|c| c == "*CAL?"));
        assert!(!cmds_4950.iter().any(|c| c == "EXITCAL"));
        assert!(!cmds_4950.iter().any(|c| c.contains("SELFCORR")));
    }

    #[test]
    fn unvalidated_calibration_workflows_are_dry_run_only_on_live_hardware() {
        assert_eq!(
            PrimaryReferenceDmm::Hp3458A.calibration_validation_status(),
            CalibrationValidationStatus::OemValidated
        );
        for dmm in PrimaryReferenceDmm::ALL {
            if dmm != PrimaryReferenceDmm::Hp3458A {
                assert_eq!(
                    dmm.calibration_validation_status(),
                    CalibrationValidationStatus::DryRunOnly,
                    "{} must remain DryRunOnly until OEM-validated",
                    dmm.label()
                );
            }
        }
        assert!(CalibratorFamily::Fluke5720A.oem_calibration_validated());
        assert!(CalibratorFamily::Fluke5450A.oem_calibration_validated());
        assert!(!CalibratorFamily::Fluke5440B.oem_calibration_validated());
        assert!(!CalibratorFamily::Datron4200A.oem_calibration_validated());

        // Datron 1281 direct current ceiling must protect rear-panel F1.6A H fuse F2
        assert_eq!(
            PrimaryReferenceDmm::Datron1281.max_direct_current_amps(),
            1.05
        );
        assert!(!PrimaryReferenceDmm::Datron1281.supports_direct_point(
            pandora_instruments::CalFunction::DcCurrent,
            1.9,
            None
        ));
        assert!(!PrimaryReferenceDmm::Datron1281.supports_direct_point(
            pandora_instruments::CalFunction::AcCurrent,
            1.9,
            Some(1000.0)
        ));
        assert!(PrimaryReferenceDmm::Datron1281.supports_direct_point(
            pandora_instruments::CalFunction::DcCurrent,
            1.0,
            None
        ));

        // Live hardware adjustment for Datron 1281 is blocked when Dry-Run Mode is off;
        // enabling universal Dry-Run Mode OR switching to Simulator permits preview.
        let mut cfg = RunConfiguration {
            operation_mode: OperationMode::ArtifactAdjustment3458A,
            primary_dmm: PrimaryReferenceDmm::Datron1281,
            meter_endpoint: EndpointConfig::Visa {
                resource: "GPIB0::16::INSTR".into(),
            },
            ..Default::default()
        };
        assert!(cfg
            .live_adjustment_block_reason(&[CalibrationPhase::Meter3458AArtifactCal])
            .is_some());
        cfg.adjustment_dry_run = true;
        assert!(cfg
            .live_adjustment_block_reason(&[CalibrationPhase::Meter3458AArtifactCal])
            .is_none());
        cfg.adjustment_dry_run = false;
        cfg.meter_endpoint = EndpointConfig::Simulated {
            profile: "datron1281".into(),
            pad: 16,
        };
        assert!(cfg
            .live_adjustment_block_reason(&[CalibrationPhase::Meter3458AArtifactCal])
            .is_none());

        // Universal Dry-Run Mode also allows previewing unvalidated calibrators (e.g. Fluke 5440B,
        // Datron 4200A) on live VISA endpoints without blocking, while live mode stays blocked.
        let mut cal_cfg = RunConfiguration {
            operation_mode: OperationMode::FullRangeAdjustment57xx,
            calibrator_family: CalibratorFamily::Fluke5440B,
            calibrator_endpoint: EndpointConfig::Visa {
                resource: "GPIB0::5::INSTR".into(),
            },
            ..Default::default()
        };
        assert!(cal_cfg
            .live_adjustment_block_reason(&[CalibrationPhase::RangeAdjustment])
            .is_some());
        cal_cfg.adjustment_dry_run = true;
        assert!(cal_cfg
            .live_adjustment_block_reason(&[CalibrationPhase::RangeAdjustment])
            .is_none());

        // Live hardware adjustment for HP 3458A remains allowed
        cfg.primary_dmm = PrimaryReferenceDmm::Hp3458A;
        cfg.meter_endpoint = EndpointConfig::Visa {
            resource: "GPIB0::22::INSTR".into(),
        };
        assert!(cfg
            .live_adjustment_block_reason(&[CalibrationPhase::Meter3458AArtifactCal])
            .is_none());
    }

    #[test]
    fn linearity_standard_y_bound_and_5450a_dcc_range() {
        assert_eq!(RangePointResult::nice_standard_symmetric_bound(0.02), 0.05);
        assert_eq!(RangePointResult::nice_standard_symmetric_bound(1.75), 2.0);
        assert_eq!(RangePointResult::nice_standard_symmetric_bound(1.94), 2.5);
        assert_eq!(RangePointResult::nice_standard_symmetric_bound(4.1), 5.0);
        assert_eq!(
            RangePointResult::nice_standard_symmetric_bound(100.0),
            200.0
        );
        assert_eq!(
            RangePointResult::nice_standard_symmetric_bound_with_floor(0.001, 0.005),
            0.005
        );
        assert!(
            (RangePointResult::nice_standard_symmetric_bound_with_floor(0.008, 0.005) - 0.01).abs()
                < 1e-12
        );
        let ac_rec = AcFlatnessPointRecord {
            point_index: 0,
            amp_index: 0,
            freq_index: 0,
            completed_at: Utc::now(),
            function: "ACV".into(),
            range_token: "10V".into(),
            programmed_amplitude: 10.0,
            unit: "V".into(),
            programmed_freq_hz: 1000.0,
            measured_freq_hz: Some(1000.0),
            measured_mean: 10.0001,
            measured_median: 10.0001,
            abs_error: 0.0001,
            error_ppm: 10.0,
            error_pct: 0.001,
            error_db: 0.0,
            flatness_vs_ref_ppm: Some(0.0),
            stdev_ppm: 6.0,
            ref_uncert_ppm: Some(4.0),
            uut_spec_ppm: Some(50.0),
            pct_of_spec: Some(20.0),
            tur: Some(12.5),
            grade: None,
            spec_source: None,
            kept_samples: 16,
            discarded_samples: 2,
            meter_temp_c: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            raw_readings: Vec::new(),
            discarded_readings: Vec::new(),
            is_reference_point: false,
            annotation: None,
            capture_context: None,
        };
        // u_a = 2 * 6 / sqrt(16) = 3.0 ppm; u_ref = 4.0 ppm => combined k=2 = 5.0 ppm
        assert!((ac_rec.combined_uncert_k2_ppm() - 5.0).abs() < 1e-9);
        assert!(Fluke5450aSpcalReference::dcc_bridge_supports_point(1.0));
        assert!(Fluke5450aSpcalReference::dcc_bridge_supports_point(
            10_000.0
        ));
        assert!(Fluke5450aSpcalReference::dcc_bridge_supports_point(
            100_000.0
        ));
        assert!(!Fluke5450aSpcalReference::dcc_bridge_supports_point(0.0));
        assert!(!Fluke5450aSpcalReference::dcc_bridge_supports_point(
            1_000_000.0
        ));
    }

    #[test]
    fn universal_dry_run_plan_covers_5450a_5440b_and_4200a() {
        // Fluke 5450A dry-run steps
        let mut cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5450A,
            operation_mode: OperationMode::FullRangeAdjustment57xx,
            ..Default::default()
        };
        let steps_5450 = simulate_adjustment_plan(&cfg);
        assert!(steps_5450.len() >= 4);
        assert!(steps_5450.iter().any(|s| s.group.contains("5450A SPCAL")));
        assert!(steps_5450
            .iter()
            .all(|s| !s.calibrator_commands.iter().any(|c| c.contains("CAL_CLST"))));

        // Fluke 5440B dry-run steps
        cfg.calibrator_family = CalibratorFamily::Fluke5440B;
        let steps_5440 = simulate_adjustment_plan(&cfg);
        assert!(steps_5440.len() >= 2);
        assert!(steps_5440.iter().any(|s| s.title.contains("5440A/B")));

        // Datron 4200A AC-only dry-run steps (zero DCV/OHM steps)
        cfg.calibrator_family = CalibratorFamily::Datron4200A;
        cfg.enabled_functions = vec!["ACV".into(), "ACI".into()];
        let steps_4200 = simulate_adjustment_plan(&cfg);
        assert!(steps_4200.iter().any(|s| s.group.contains("4200A ACV")));
        assert!(steps_4200.iter().any(|s| s.group.contains("4200A ACI")));
        assert!(steps_4200
            .iter()
            .all(|s| !s.group.contains("DCV") && !s.group.contains("OHM")));

        // Disciplined role assignment slot letters
        assert_eq!(
            crate::DisciplinedRoleAssignment::RefAToDutB.ref_slot_letter(),
            "A"
        );
        assert_eq!(
            crate::DisciplinedRoleAssignment::RefAToDutB.dut_slot_letter(),
            "B"
        );
        assert_eq!(
            crate::DisciplinedRoleAssignment::DutAToRefB.ref_slot_letter(),
            "B"
        );
        assert_eq!(
            crate::DisciplinedRoleAssignment::DutAToRefB.dut_slot_letter(),
            "A"
        );
    }
}
