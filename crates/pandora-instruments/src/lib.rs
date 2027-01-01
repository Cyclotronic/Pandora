//! Typed instrument models, state snapshots, and documented protocol invariants
//! for Fluke 5700A / 5720A / 5730A (+ 5725A) and HP / Agilent / Keysight 3458A.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub mod datron1271;
pub mod datron1281;
pub mod datron4708;
pub mod datron4950;
pub mod dmm6500;
pub mod fluke5440b;
pub mod fluke5450a;
pub mod fluke5700;
pub mod fluke5790a;
pub mod fluke8508a;
pub mod hp34420a;
pub mod hp3458a;
pub mod ial;
pub mod keithley182;
pub mod keithley2001;
pub mod keithley2002;
pub mod keithley2182;
pub mod mil6010b;
pub mod probe;
pub mod scanner;
pub mod siglent_sdm3065x;
pub mod smu;
pub mod thermal;
pub mod thp_sensor;
pub mod units;

pub use datron1271::{
    covering_1271_range, datron1271_uncertainty_for_value, format_1271_range_label,
    Datron1271AcFilterBand, Datron1271CalWindow, Datron1271Coupling, Datron1271Driver,
    Datron1271Error, Datron1271Function, Datron1271GuardMode, Datron1271Identity,
    Datron1271InputTerminal, Datron1271LiveState, Datron1271MeasureConfig, Datron1271Options,
    Datron1271Reading, Datron1271Resolution, Datron1271SelfTestResult, Datron1271Uncertainty,
    DATRON1271_ACI_RANGES_A, DATRON1271_ACV_RANGES_V, DATRON1271_DCI_RANGES_A,
    DATRON1271_DCV_RANGES_V, DATRON1271_OHM_RANGES, DATRON1271_TRUE_OHM_RANGES,
};
pub use datron1281::{
    covering_1281_range, datron1281_uncertainty_for_value, format_1281_range_label,
    Datron1281AcFilterBand, Datron1281CalWindow, Datron1281Coupling, Datron1281Driver,
    Datron1281Error, Datron1281Function, Datron1281GuardMode, Datron1281Identity,
    Datron1281InputTerminal, Datron1281LiveState, Datron1281MeasureConfig, Datron1281Options,
    Datron1281Reading, Datron1281Resolution, Datron1281SelfTestResult, Datron1281Uncertainty,
    DATRON1281_ACI_RANGES_A, DATRON1281_ACV_RANGES_V, DATRON1281_DCI_RANGES_A,
    DATRON1281_DCV_RANGES_V, DATRON1281_OHM_RANGES, DATRON1281_TRUE_OHM_RANGES,
};
pub use datron4708::{format_datron_m_for_range, DatronModel};
pub use datron4950::{
    covering_4950_range, datron4950_uncertainty_for_value, format_4950_range_label,
    Datron4950AcFilterBand, Datron4950CalWindow, Datron4950Coupling, Datron4950Driver,
    Datron4950Error, Datron4950Function, Datron4950GuardMode, Datron4950Identity,
    Datron4950InputTerminal, Datron4950LiveState, Datron4950MeasureConfig, Datron4950Options,
    Datron4950Reading, Datron4950Resolution, Datron4950SelfTestResult, Datron4950Uncertainty,
    DATRON4950_ACI_RANGES_A, DATRON4950_ACV_RANGES_V, DATRON4950_DCI_RANGES_A,
    DATRON4950_DCV_RANGES_V, DATRON4950_OHM_RANGES, DATRON4950_TRUE_OHM_RANGES,
};
pub use fluke5440b::{
    cmd_sout as build_5440b_sout_cmd, fluke5440b_uncertainty_abs_volts, fluke5440b_uncertainty_ppm,
    format_sout_voltage as format_5440b_sout_voltage, lookup_fluke5440b_range, Fluke5440bCalWindow,
    Fluke5440bDriver, Fluke5440bError, Fluke5440bLiveState, Fluke5440bRangeSpec,
    Fluke5440bSetupStatus, Fluke5440bSpsb, FLUKE_5440B_DIVIDER_MAX_VOLTS,
    FLUKE_5440B_DIVIDER_RANGES, FLUKE_5440B_HV_STBY_THRESHOLD_V, FLUKE_5440B_MAX_VOLTS,
    FLUKE_5440B_NORMAL_RANGES,
};
pub use fluke5450a::{
    build_entry_cmd as build_5450a_entry_cmd, build_output_cmd as build_5450a_output_cmd,
    build_personality_cmd as build_5450a_personality_cmd, fluke5450a_check_current_voltage_limits,
    fluke5450a_spec_for_nominal, fluke5450a_uncertainty_ppm,
    parse_value_reply as parse_5450a_value_reply, snap_to_5450a_cardinal, Fluke5450aCalSwitchState,
    Fluke5450aCalWindow, Fluke5450aCardinalSpec, Fluke5450aDriver, Fluke5450aError,
    Fluke5450aErrorUnits, Fluke5450aLiveState, Fluke5450aMode, Fluke5450aMultiplier,
    Fluke5450aOutputState, Fluke5450aSpcalStepResult, Fluke5450aStatus,
    Fluke5450aTwoWireEnhancementResult, FLUKE_5450A_CARDINAL_OHMS, FLUKE_5450A_SPECS,
};
pub use fluke5700::{
    append_cal_shifts_csv, build_calcheck_execution_from_text, parse_fluke_cal_report,
    parse_state_reply, FlukeCalInternalRef, FlukeCalReportKind, FlukeCalShiftRow,
    FlukeCalStandardUsed, FlukeDiagScope, ParsedFlukeCalReport,
};
pub use fluke5790a::{
    covering_5790a_range, covering_5790a_range_v, default_a40b_shunt_ohms_for_current,
    format_5790a_range_label, parse_5790a_cal_report, Fluke5790ACalConstRow,
    Fluke5790ACalDateEntry, Fluke5790ACalReport, Fluke5790ACalReportKind, Fluke5790ACalShiftRow,
    Fluke5790ADcZeroResult, Fluke5790ADriver, Fluke5790AError, Fluke5790AInput,
    Fluke5790ALiveState, Fluke5790AParsedCalReport, Fluke5790AReading, Fluke5790ASelfTestResult,
    Fluke5790Model, FLUKE_5790A_MIN_MEASURABLE_V, FLUKE_5790A_RANGES_V, FLUKE_5790A_RANGE_LABELS,
    FLUKE_5790A_VOLTAGE_RANGES_V,
};
pub use fluke8508a::{
    covering_8508a_range, fluke8508a_uncertainty_for_value, format_8508a_range_label,
    Fluke8508aAcFilterBand, Fluke8508aCalWindow, Fluke8508aCoupling, Fluke8508aDriver,
    Fluke8508aError, Fluke8508aFunction, Fluke8508aGuardMode, Fluke8508aIdentity,
    Fluke8508aInputTerminal, Fluke8508aLiveState, Fluke8508aMeasureConfig, Fluke8508aOptions,
    Fluke8508aReading, Fluke8508aResolution, Fluke8508aSelfTestResult, Fluke8508aUncertainty,
    FLUKE8508A_ACI_RANGES_A, FLUKE8508A_ACV_RANGES_V, FLUKE8508A_DCI_RANGES_A,
    FLUKE8508A_DCV_RANGES_V, FLUKE8508A_OHM_RANGES, FLUKE8508A_TRUE_OHM_RANGES,
};
pub use hp34420a::{
    compute_thermal_reversal, covering_34420a_range, format_34420a_range_label,
    hp34420a_uncertainty_for_value, low_level_pcal_34420a_adjustment_steps,
    standard_34420a_adjustment_steps, validate_34420a_range, Hp34420aAdjustmentStatus,
    Hp34420aAdjustmentStep, Hp34420aAdjustmentTier, Hp34420aCalWindow, Hp34420aChannel,
    Hp34420aDigitalFilterResponse, Hp34420aDriver, Hp34420aError, Hp34420aFilterType,
    Hp34420aFunction, Hp34420aIdentity, Hp34420aLiveState, Hp34420aMeasureConfig, Hp34420aReading,
    Hp34420aSelfTestResult, Hp34420aThermalReversalReading, Hp34420aUncertainty,
    Hp34420aVoltageLimit, HP34420A_CH1_DCV_RANGES_V, HP34420A_CH2_DCV_RANGES_V,
    HP34420A_DEFAULT_SECURITY_CODE, HP34420A_DRY_CIRCUIT_OHM_RANGES, HP34420A_LOW_POWER_OHM_RANGES,
    HP34420A_OHM_RANGES,
};
pub use hp3458a::{
    covering_3458a_range, format_3458a_range_label, HP3458A_ACI_RANGES_A, HP3458A_ACV_RANGES_V,
    HP3458A_DCI_RANGES_A, HP3458A_DCV_RANGES_V, HP3458A_OHM_RANGES,
};
pub use ial::*;
pub use keithley182::{
    compute_182_thermal_reversal, covering_182_range, format_182_range_label,
    keithley182_uncertainty_for_value, low_level_pcal_182_adjustment_steps, range_to_ddc_code,
    standard_182_adjustment_steps, validate_182_range, Keithley182AdjustmentStatus,
    Keithley182AdjustmentStep, Keithley182AdjustmentTier, Keithley182CalWindow,
    Keithley182DigitalFilter, Keithley182Driver, Keithley182Error, Keithley182Identity,
    Keithley182IntegrationRate, Keithley182LiveState, Keithley182MeasureConfig, Keithley182Reading,
    Keithley182Resolution, Keithley182SelfTestResult, Keithley182ThermalReversalReading,
    Keithley182TriggerMode, Keithley182Uncertainty, KEITHLEY182_DCV_RANGES_V,
    KEITHLEY182_MAX_DISPLAY_CHARS, KEITHLEY182_MAX_INPUT_V,
};
pub use keithley2001::{
    covering_2001_range, format_2001_range_label, keithley2001_uncertainty_for_value,
    Keithley1801AdjustmentStep, Keithley1801FilterSpeed, Keithley2001AdjustmentStatus,
    Keithley2001AutozeroType, Keithley2001CalWindow, Keithley2001Driver, Keithley2001Error,
    Keithley2001FilterType, Keithley2001Function, Keithley2001Identity, Keithley2001LiveState,
    Keithley2001MeasureConfig, Keithley2001Options, Keithley2001Reading,
    Keithley2001SelfTestResult, Keithley2001Uncertainty, KEITHLEY1801_ACV_RANGES_V,
    KEITHLEY1801_DCV_RANGES_V, KEITHLEY1801_OHM4W_RANGES, KEITHLEY2001_ACI_RANGES_A,
    KEITHLEY2001_ACV_RANGES_V, KEITHLEY2001_DCI_RANGES_A, KEITHLEY2001_DCV_RANGES_V,
    KEITHLEY2001_OHM2W_RANGES, KEITHLEY2001_OHM4W_RANGES,
};
pub use keithley2002::{
    covering_2002_range, format_2002_range_label, keithley2002_acv_accuracy_term_for_mode,
    keithley2002_acv_uncertainty_for_mode, keithley2002_uncertainty_for_value, Keithley2002AcvMode,
    Keithley2002AutozeroType, Keithley2002CalStatus, Keithley2002CalStep, Keithley2002CalWindow,
    Keithley2002Driver, Keithley2002Error, Keithley2002FilterType, Keithley2002Function,
    Keithley2002Identity, Keithley2002LiveState, Keithley2002MeasureConfig,
    Keithley2002MemoryOption, Keithley2002Options, Keithley2002Reading, Keithley2002ScannerOption,
    Keithley2002SelfTestResult, Keithley2002Uncertainty, KEITHLEY2002_ACI_RANGES_A,
    KEITHLEY2002_ACV_LFRMS_SPECS, KEITHLEY2002_ACV_RANGES_V, KEITHLEY2002_DCI_RANGES_A,
    KEITHLEY2002_DCV_RANGES_V, KEITHLEY2002_OHM2W_RANGES, KEITHLEY2002_OHM4W_RANGES,
};
pub use keithley2182::{
    compute_2182_thermal_reversal, covering_2182_range, format_2182_range_label,
    keithley2182_noise_floor_nv_pp, keithley2182_uncertainty_for_value,
    low_level_pcal_2182_adjustment_steps, standard_2182_adjustment_steps, validate_2182_range,
    Keithley2182AdjustmentStatus, Keithley2182AdjustmentStep, Keithley2182AdjustmentTier,
    Keithley2182CalWindow, Keithley2182Channel, Keithley2182Driver, Keithley2182Error,
    Keithley2182FilterMode, Keithley2182Function, Keithley2182Identity, Keithley2182LiveState,
    Keithley2182MeasureConfig, Keithley2182Reading, Keithley2182SelfTestResult,
    Keithley2182ThermalReversalReading, Keithley2182Uncertainty, Keithley2182Variant,
    KEITHLEY2182_CH1_DCV_RANGES_V, KEITHLEY2182_CH1_MAX_INPUT_V, KEITHLEY2182_CH2_DCV_RANGES_V,
    KEITHLEY2182_CH2_MAX_INPUT_V, KEITHLEY2182_DEFAULT_SECURITY_CODE,
};
pub use mil6010b::{
    compute_bridge_values, compute_measurand_uncertainty, is_status_standby_busy,
    mil6010b_bridge_uncertainty_ppm, mil6010b_error_code_info,
    parse_error_reply as parse_mil6010b_error_reply,
    parse_measurement_reply as parse_mil6010b_reply,
    parse_status_reply as parse_mil6010b_status_reply, Mil6010bBridgeError, Mil6010bConfig,
    Mil6010bDriver, Mil6010bError, Mil6010bLiveState, Mil6010bOrientation, Mil6010bReading,
    Mil6010bStatus, MIL6010B_DEFAULT_GPIB_PAD, MIL6010B_MAX_IX_MA, MIL6010B_MAX_RATIO,
    MIL6010B_MIN_IX_MA,
};
pub use pandora_transport::TransportError;
pub use probe::{
    build_display_label_commands, build_display_restore_commands, restore_display_normal,
    restore_endpoint_display, sanitize_display_label, validate_instrument_endpoint,
    write_display_label, InstrumentProbeCapabilities, InstrumentProbeKind,
    InstrumentValidationResult,
};
pub use scanner::{scan_gpib_bus, GpibScanHit, GpibScannedKind};
pub use siglent_sdm3065x::{
    covering_sdm3065x_range, format_sdm3065x_range_label, sdm3065x_uncertainty_for_value,
    snap_sdm3065x_nplc, SiglentSdm3065xAccuracyTerm, SiglentSdm3065xAutozero,
    SiglentSdm3065xCalWindow, SiglentSdm3065xDriver, SiglentSdm3065xError, SiglentSdm3065xFunction,
    SiglentSdm3065xIdentity, SiglentSdm3065xLiveState, SiglentSdm3065xMeasureConfig,
    SiglentSdm3065xReading, SiglentSdm3065xSelfTestResult, SiglentSdm3065xTriggerSource,
    SiglentSdm3065xUncertainty, SDM3065X_ACI_RANGES_A, SDM3065X_ACV_RANGES_V,
    SDM3065X_DCI_RANGES_A, SDM3065X_DCV_RANGES_V, SDM3065X_MAX_NPLC, SDM3065X_MIN_NPLC,
    SDM3065X_OHM2W_RANGES, SDM3065X_OHM4W_RANGES, SDM3065X_VALID_NPLC,
};
pub use thermal::{
    Arroyo5300Config, Arroyo5300Driver, Arroyo5300SensorType, Fluke1529Driver, Fluke1529Reading,
    Keithley2510Config, Keithley2510Driver, Keithley2510Transducer, SimThermalChamber,
    SimThermalSnapshot, TecControllerKind, TecLiveReading, TecPidParams, TecSafetyLimits,
    ThermalDriverError, ThermalReferenceSensor,
};
pub use units::{fluke_idn_has_5725a, human_calibrator_range_label};

/// Offline reference text for one instrument family (operation, communication, service),
/// embedded in the binary at build time so help browsing needs no network and no instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstrumentReferenceDocs {
    /// Display name of the instrument family.
    pub family: &'static str,
    pub operation_md: &'static str,
    pub communication_md: &'static str,
    pub service_md: &'static str,
}

/// Embedded reference text for the meter and calibrator families, in a fixed order:
/// HP 3458A, Fluke 5700A series, Fluke 5450A, Datron 4708 / 4808, Fluke 5790A, Keithley 2002,
/// Datron 1281, Datron 1271, Datron 4950, Fluke 8508A, Keithley 2001, HP / Agilent 34420A,
/// Keithley 182 / 182-M, Keithley 2182 / 2182A, Siglent SDM3065X.
pub fn all_reference_docs() -> [&'static InstrumentReferenceDocs; 16] {
    static HP3458A: InstrumentReferenceDocs = hp3458a::REFERENCE_DOCS;
    static FLUKE5700: InstrumentReferenceDocs = fluke5700::REFERENCE_DOCS;
    static FLUKE5440B: InstrumentReferenceDocs = fluke5440b::REFERENCE_DOCS;
    static FLUKE5450A: InstrumentReferenceDocs = fluke5450a::REFERENCE_DOCS;
    static DATRON4708: InstrumentReferenceDocs = datron4708::REFERENCE_DOCS;
    static FLUKE5790A: InstrumentReferenceDocs = fluke5790a::REFERENCE_DOCS;
    static KEITHLEY2002: InstrumentReferenceDocs = keithley2002::REFERENCE_DOCS;
    static DATRON1281: InstrumentReferenceDocs = datron1281::REFERENCE_DOCS;
    static DATRON1271: InstrumentReferenceDocs = datron1271::REFERENCE_DOCS;
    static DATRON4950: InstrumentReferenceDocs = datron4950::REFERENCE_DOCS;
    static FLUKE8508A: InstrumentReferenceDocs = fluke8508a::REFERENCE_DOCS;
    static KEITHLEY2001: InstrumentReferenceDocs = keithley2001::REFERENCE_DOCS;
    static HP34420A: InstrumentReferenceDocs = hp34420a::REFERENCE_DOCS;
    static KEITHLEY182: InstrumentReferenceDocs = keithley182::REFERENCE_DOCS;
    static KEITHLEY2182: InstrumentReferenceDocs = keithley2182::REFERENCE_DOCS;
    static SIGLENT_SDM3065X: InstrumentReferenceDocs = siglent_sdm3065x::REFERENCE_DOCS;
    [
        &HP3458A,
        &FLUKE5700,
        &FLUKE5440B,
        &FLUKE5450A,
        &DATRON4708,
        &FLUKE5790A,
        &KEITHLEY2002,
        &DATRON1281,
        &DATRON1271,
        &DATRON4950,
        &FLUKE8508A,
        &KEITHLEY2001,
        &HP34420A,
        &KEITHLEY182,
        &KEITHLEY2182,
        &SIGLENT_SDM3065X,
    ]
}

/// Hardware state truthfulness indicator: never show cached values when hardware state is unverified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HardwareStateCertainty {
    #[default]
    Verified,
    LocalControlUnknown,
    Unknown {
        reason: String,
    },
}

/// HP 3458A offset-compensated ohms (`OCOMP`) policy (`OFF` or `ON`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MeterOcompMode {
    /// Disables `OCOMP` (`OCOMP OFF; DELAY -1`).
    Off,
    /// Enables `OCOMP ON` + configured `DELAY` on 3458A OCOMP-capable resistance ranges.
    #[default]
    #[serde(alias = "on_up_to_100k", alias = "on_up_to_10k")]
    On,
}

impl MeterOcompMode {
    pub const ALL: [Self; 2] = [Self::Off, Self::On];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::On => "ON",
        }
    }
}

/// Supported Fluke multifunction calibrator models in the 5700 family.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CalibratorModel {
    Fluke5700Aep,
    Fluke5700A,
    Fluke5720A,
    Fluke5730A,
    Fluke5440B,
    Fluke5450A,
    Datron4808,
    Datron4708,
    Datron4200A,
}

/// Primary electrical function active on the calibrator or reference DMM.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CalFunction {
    DcVolts,
    AcVolts,
    DcCurrent,
    AcCurrent,
    Resistance2W,
    Resistance4W,
    WidebandAc,
}

/// Real-time telemetry snapshot of the Fluke 5700/5720/5730A for the Virtual Front Panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibratorLiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    #[serde(default)]
    pub live_uncert_ppm: Option<f64>,
    #[serde(default)]
    pub cur_post: String,
    pub updated_at: DateTime<Utc>,
    pub model: CalibratorModel,
    pub serial: String,
    pub firmware: String,
    pub operate: bool,
    pub high_voltage_active: bool,
    pub function: Option<CalFunction>,
    pub output_value: f64,
    pub output_unit: String,
    pub frequency_hz: f64,
    pub active_range: String,
    pub range_locked: bool,
    pub ext_sense: bool,
    pub ext_guard: bool,
    pub boost_5725a: bool,
    pub cal_switch_enabled: Option<bool>,
    pub cal_temp_c: Option<f64>,
    pub last_fault: Option<(u16, String)>,
}

impl CalibratorLiveState {
    /// Returns `true` when a Fluke 5725A amplifier is attached (`boost_5725a == true`) **and**
    /// is actively routed for the current range/output (1 kV ACV range or 11 A DCI/ACI current
    /// ranges / `5725A` current post). Returns `false` when the 5725A is merely present in
    /// standby/ready mode on standard mainframe ranges.
    pub fn is_5725a_actively_used(&self) -> bool {
        if !self.boost_5725a {
            return false;
        }
        let rng = self.active_range.to_ascii_uppercase();
        if rng.contains("5725") || rng.contains("11A") {
            return true;
        }
        let post_5725 = self.cur_post.to_ascii_uppercase().contains("5725");
        match self.function {
            Some(CalFunction::AcVolts) => {
                self.output_value.abs() > 220.0 || rng.contains("1100") || rng.contains("1000")
            }
            Some(CalFunction::DcCurrent | CalFunction::AcCurrent) => {
                post_5725 || self.output_value.abs() > 2.2
            }
            _ => false,
        }
    }
}

/// HP/Agilent/Keysight 3458A front-panel VFD display control state (`DISP?`: `0`=OFF, `1`=ON, `2`=MSG, `3`=CLR).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Hp3458ADisplayState {
    Off,
    On,
    Msg,
    Clr,
}

impl Hp3458ADisplayState {
    pub fn from_disp_code(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Off),
            1 => Some(Self::On),
            2 => Some(Self::Msg),
            3 => Some(Self::Clr),
            _ => None,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "VFD OFF",
            Self::On => "VFD ON",
            Self::Msg => "VFD MSG",
            Self::Clr => "VFD CLR",
        }
    }
}

/// Real-time telemetry snapshot of the HP 3458A Reference DMM for the Virtual Front Panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meter3458ALiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    #[serde(default)]
    pub display_state: Option<Hp3458ADisplayState>,
    #[serde(default)]
    pub acv_mode: String,
    #[serde(default)]
    pub lfilter_on: bool,
    #[serde(default)]
    pub acband_hz: Option<(f64, f64)>,
    #[serde(default)]
    pub ocomp_on: bool,
    #[serde(default)]
    pub delay_secs: Option<f64>,
    pub updated_at: DateTime<Utc>,
    pub id_string: String,
    pub active_function: String,
    pub meter_range: f64,
    pub nplc: f64,
    /// Active HP 3458A aperture time in seconds (`APER`, `5e-7 ..= 1.0` s) when measuring ACV/ACI.
    #[serde(default)]
    pub aperture_secs: Option<f64>,
    pub target_reads: usize,
    pub current_read_index: usize,
    pub latest_reading: Option<f64>,
    pub rolling_mean: Option<f64>,
    pub rolling_stdev: Option<f64>,
    pub spread_ppm: Option<f64>,
    #[serde(default)]
    pub rolling_median: Option<f64>,
    #[serde(default)]
    pub rolling_min: Option<f64>,
    #[serde(default)]
    pub rolling_max: Option<f64>,
    #[serde(default)]
    pub measured_sample_ms: Option<f64>,
    pub internal_temp_c: Option<f64>,
    pub last_acal_temp_c: Option<f64>,
}

impl Meter3458ALiveState {
    /// Constructs an unverified `Meter3458ALiveState` carrying an explicit `Unknown` reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            display_state: None,
            acv_mode: "SETACV SYNC".to_string(),
            lfilter_on: false,
            acband_hz: None,
            ocomp_on: false,
            delay_secs: None,
            updated_at: Utc::now(),
            id_string: String::new(),
            active_function: "DCV".to_string(),
            meter_range: 10.0,
            nplc: 10.0,
            aperture_secs: None,
            target_reads: 0,
            current_read_index: 0,
            latest_reading: None,
            rolling_mean: None,
            rolling_stdev: None,
            spread_ppm: None,
            rolling_median: None,
            rolling_min: None,
            rolling_max: None,
            measured_sample_ms: None,
            internal_temp_c: None,
            last_acal_temp_c: None,
        }
    }

    /// Returns `true` when the 3458A internal temperature has drifted >= 1.0 C since last `ACAL`.
    pub fn acal_recommended(&self) -> bool {
        match (self.internal_temp_c, self.last_acal_temp_c) {
            (Some(now), Some(acal)) => (now - acal).abs() >= 1.0,
            _ => true,
        }
    }
}

#[cfg(test)]
mod reference_docs_tests {
    use super::*;

    #[test]
    fn every_embedded_reference_text_is_non_empty_and_starts_with_a_title() {
        let all = all_reference_docs();
        assert_eq!(all.len(), 16);
        for docs in all {
            assert!(!docs.family.trim().is_empty());
            for (name, text) in [
                ("operation", docs.operation_md),
                ("communication", docs.communication_md),
                ("service", docs.service_md),
            ] {
                assert!(
                    text.starts_with("# "),
                    "{} {name} text must begin with a `# ` title",
                    docs.family
                );
                assert!(
                    text.lines().count() > 1,
                    "{} {name} text is only a title",
                    docs.family
                );
            }
        }
    }

    #[test]
    fn family_names_are_distinct() {
        let all = all_reference_docs();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.family, b.family);
            }
        }
    }
}
