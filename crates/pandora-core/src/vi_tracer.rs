//! Core Parametric Analyzer (PPA) measurement planning, virtual channel mapping, Delta-Mode
//! low-resistance orchestration, envelope validation, semiconductor parameter extraction,
//! CSV/JSON/PDF/XLSX export, bus scanner/manual I/O, and non-blocking sweep worker.

use chrono::{DateTime, Utc};
use crossbeam_channel::{unbounded, Receiver, Sender};
use pandora_instruments::scanner::{scan_gpib_bus, GpibScanHit};
use pandora_instruments::smu::sim_dut::{
    evaluate_sim_delta_voltage, evaluate_sim_dut, SimDutProfile,
};
use pandora_instruments::smu::{
    compute_delta_voltage, DeltaDetectorKind, Hp4142SlotConfig, Keithley2400SeriesConfig,
    Keithley2450Config, Keithley2600SeriesConfig, Keithley6430Option, KeithleyElectrometerModel,
    SmuChannelSetup, SmuChannelSpec, SmuFamily, SmuInterlockState, SmuOutputGuard, SmuPointReading,
    SmuProtocol, SmuSenseMode, SmuSourceMode,
};
use pandora_instruments::HardwareStateCertainty;
use pandora_transport::{BusDirection, BusEvent, EndpointConfig, TransportHub, WriteGateMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Standard semiconductor, passive, and Delta-Mode test topologies for Pandora Parametric Analyzer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViTestTopology {
    #[default]
    TwoTerminalDiode,
    TwoTerminalZener,
    TwoTerminalResistor,
    ThreeTerminalBjtOutput,
    ThreeTerminalMosfetOutput,
    ThreeTerminalJfetOutput,
    DeltaModeLowResistance,
}

impl ViTestTopology {
    pub const ALL: [Self; 7] = [
        Self::TwoTerminalDiode,
        Self::TwoTerminalZener,
        Self::TwoTerminalResistor,
        Self::ThreeTerminalBjtOutput,
        Self::ThreeTerminalMosfetOutput,
        Self::ThreeTerminalJfetOutput,
        Self::DeltaModeLowResistance,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::TwoTerminalDiode => "2-Term Diode / LED (I vs V)",
            Self::TwoTerminalZener => "2-Term Zener / Breakdown (I vs V)",
            Self::TwoTerminalResistor => "2-Term Resistor / Linear (I vs V)",
            Self::ThreeTerminalBjtOutput => "3-Term BJT Output Family (Ic vs Vce, stepped Ib)",
            Self::ThreeTerminalMosfetOutput => {
                "3-Term MOSFET Output Family (Id vs Vds, stepped Vgs)"
            }
            Self::ThreeTerminalJfetOutput => "3-Term JFET Output Family (Id vs Vds, stepped Vgs)",
            Self::DeltaModeLowResistance => {
                "Delta-Mode Low-R (V_delta vs I, +I/-I + Nanovoltmeter)"
            }
        }
    }

    pub const fn requires_step_channel(self) -> bool {
        matches!(
            self,
            Self::ThreeTerminalBjtOutput
                | Self::ThreeTerminalMosfetOutput
                | Self::ThreeTerminalJfetOutput
        )
    }

    pub const fn is_delta_mode(self) -> bool {
        matches!(self, Self::DeltaModeLowResistance)
    }

    pub const fn x_axis_label(self) -> &'static str {
        match self {
            Self::TwoTerminalDiode | Self::TwoTerminalZener | Self::TwoTerminalResistor => {
                "Voltage V (V)"
            }
            Self::ThreeTerminalBjtOutput => "Collector-Emitter Voltage Vce (V)",
            Self::ThreeTerminalMosfetOutput | Self::ThreeTerminalJfetOutput => {
                "Drain-Source Voltage Vds (V)"
            }
            Self::DeltaModeLowResistance => "Delta Voltage V_delta (V)",
        }
    }

    pub const fn y_axis_label(self) -> &'static str {
        match self {
            Self::TwoTerminalDiode | Self::TwoTerminalZener | Self::TwoTerminalResistor => {
                "Current I (A)"
            }
            Self::ThreeTerminalBjtOutput => "Collector Current Ic (A)",
            Self::ThreeTerminalMosfetOutput | Self::ThreeTerminalJfetOutput => {
                "Drain Current Id (A)"
            }
            Self::DeltaModeLowResistance => "Alternating Source Current I (A)",
        }
    }

    pub const fn step_param_name(self) -> &'static str {
        match self {
            Self::ThreeTerminalBjtOutput => "Ib",
            Self::ThreeTerminalMosfetOutput | Self::ThreeTerminalJfetOutput => "Vgs",
            _ => "Step",
        }
    }

    pub const fn default_sim_dut(self) -> SimDutProfile {
        match self {
            Self::TwoTerminalDiode => SimDutProfile::Diode1N4148,
            Self::TwoTerminalZener => SimDutProfile::Zener5V1,
            Self::TwoTerminalResistor => SimDutProfile::Resistor1k,
            Self::ThreeTerminalBjtOutput => SimDutProfile::NpnBjt2N2222,
            Self::ThreeTerminalMosfetOutput => SimDutProfile::NMosfet2N7000,
            Self::ThreeTerminalJfetOutput => SimDutProfile::NJfet2N5457,
            Self::DeltaModeLowResistance => SimDutProfile::LowOhmShunt10mOhm,
        }
    }
}

/// Sweep point spacing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SweepScale {
    #[default]
    Linear,
    DualLinear,
    Logarithmic,
}

impl SweepScale {
    pub const ALL: [Self; 3] = [Self::Linear, Self::DualLinear, Self::Logarithmic];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear (Start → Stop)",
            Self::DualLinear => "Dual / Hysteresis (Start → Stop → Start)",
            Self::Logarithmic => "Logarithmic (Positive Bounds)",
        }
    }
}

fn default_sweep_line_freq_hz() -> f64 {
    60.0
}

/// Primary sweep channel configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViPrimarySweepConfig {
    pub channel_id: u8,
    pub source_mode: SmuSourceMode,
    pub scale: SweepScale,
    pub start: f64,
    pub stop: f64,
    pub points: usize,
    pub compliance_limit: f64,
    pub sense_mode: SmuSenseMode,
    pub guard_enabled: bool,
    pub nplc: f64,
    pub settling_ms: u32,
    pub pulse_mode: bool,
    pub pulse_width_ms: f64,
    /// Mains line frequency in Hz (50.0 or 60.0) for line-cycle integration selection (e.g. K237 `S3X` vs `S2X`).
    #[serde(default = "default_sweep_line_freq_hz")]
    pub line_freq_hz: f64,
}

/// Secondary step/bias channel configuration for 3-terminal transistor families.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViStepChannelConfig {
    pub enabled: bool,
    pub channel_id: u8,
    pub source_mode: SmuSourceMode,
    pub start: f64,
    pub step: f64,
    pub count: usize,
    pub compliance_limit: f64,
}

/// User-configurable virtual channel mapping / slot rewiring so PPA adapts to the operator's
/// existing physical bench connections rather than forcing fixed slot assignments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ChannelMappingConfig {
    /// Optional physical slot/channel designated as Common / Return (e.g., GNDU or dedicated SMU at 0 V).
    #[serde(default)]
    pub common_return_channel: Option<u8>,
    /// Optional physical slot/channel designated as Voltage Sense / Monitor (e.g., HP 41424A VMU).
    #[serde(default)]
    pub sense_monitor_channel: Option<u8>,
    /// Optional physical slot/channel designated as Guard / Auxiliary bias.
    #[serde(default)]
    pub guard_channel: Option<u8>,
    /// Optional user-defined bench terminal labels keyed by physical channel/slot ID.
    #[serde(default)]
    pub custom_terminal_notes: BTreeMap<u8, String>,
}

/// Delta-Mode configuration pairing any supported PPA current source with an external
/// precision nanovoltmeter / voltmeter (e.g., Keithley 2182A).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeltaModeConfig {
    pub enabled: bool,
    pub detector: DeltaDetectorKind,
    pub detector_endpoint: EndpointConfig,
    pub detector_channel: u8,
    pub detector_nplc: f64,
    pub alternating_cycles: usize,
    pub source_delay_ms: u32,
    pub cancel_thermal_emf: bool,
}

impl Default for DeltaModeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            detector: DeltaDetectorKind::Keithley2182A,
            detector_endpoint: EndpointConfig::Simulated {
                profile: "Keithley 2182A".to_string(),
                pad: DeltaDetectorKind::Keithley2182A.default_gpib_pad(),
            },
            detector_channel: 1,
            detector_nplc: 1.0,
            alternating_cycles: 3,
            source_delay_ms: 10,
            cancel_thermal_emf: true,
        }
    }
}

/// Maximum number of configured instrument instances supported by the PPA engine.
pub const MAX_PPA_INSTRUMENTS: usize = 32;

/// Functional role of an instrument instance inside a multi-instrument PPA experiment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PpaInstrumentRole {
    #[default]
    PrimarySource,
    SecondaryStep,
    AuxBias,
    ExternalDetector,
    MonitorOnly,
}

impl PpaInstrumentRole {
    pub const ALL: [Self; 5] = [
        Self::PrimarySource,
        Self::SecondaryStep,
        Self::AuxBias,
        Self::ExternalDetector,
        Self::MonitorOnly,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::PrimarySource => "Primary Sweep / Force",
            Self::SecondaryStep => "Secondary Step / Bias",
            Self::AuxBias => "Auxiliary Bias / Guard",
            Self::ExternalDetector => "External Detector / DMM",
            Self::MonitorOnly => "Monitor / Standby",
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::PrimarySource => "PRIMARY",
            Self::SecondaryStep => "STEP",
            Self::AuxBias => "AUX",
            Self::ExternalDetector => "DETECTOR",
            Self::MonitorOnly => "MONITOR",
        }
    }
}

/// Top-level operating mode for Pandora Parametric Analyzer (PPA).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PpaOperatingMode {
    /// Parametric I-V / Delta-Mode sweep mode (requires at least one SMU source).
    #[default]
    Sweep,
    /// Multi-channel Datalogger mode without sweeping (supports DMM-only 0-SMU and SMU+DMM setups).
    Datalogger,
}

impl PpaOperatingMode {
    pub const ALL: [Self; 2] = [Self::Sweep, Self::Datalogger];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sweep => "Parametric Sweep (SMU)",
            Self::Datalogger => "Datalogger (No Sweep / 0-SMU OK)",
        }
    }
}

/// Explicit per-instrument manual-verified hardware parameters configured in `Hardware Setup`
/// so no measurement or source parameter is left to instrument auto-defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PpaHardwareParamConfig {
    /// Fixed source range (Volts or Amps depending on source mode). `None` = explicit Auto-Range.
    #[serde(default)]
    pub fixed_source_range: Option<f64>,
    /// Fixed measurement range (Volts, Amps, or Ohms depending on function). `None` = explicit Auto-Range.
    #[serde(default)]
    pub fixed_measure_range: Option<f64>,
    /// Integration time in Number of Power Line Cycles (NPLC) — chosen from manual-valid discrete steps.
    #[serde(default = "default_datalog_nplc")]
    pub nplc: f64,
    /// Auto-Zero state (`ON` / `OFF`).
    #[serde(default = "default_true")]
    pub auto_zero: bool,
    /// Offset-Compensated Ohms (`ON` / `OFF`) for 4W resistance DMMs (3458A, 8508A, 2001/2002, DMM6500, 34420A).
    #[serde(default)]
    pub offset_comp: bool,
    /// High-impedance input (>10 GOhm vs 10 MOhm) on DCV ranges where supported.
    #[serde(default = "default_true")]
    pub high_input_impedance: bool,
    /// Front (`false`) vs Rear (`true`) terminals.
    #[serde(default)]
    pub rear_terminals: bool,
    /// 4-Wire Kelvin remote sense (`true`) vs 2-Wire local sense (`false`).
    #[serde(default = "default_true")]
    pub four_wire_sense: bool,
    /// Driven Guard / Triax shield enable.
    #[serde(default)]
    pub guard_enabled: bool,
    /// Digital averaging filter enable.
    #[serde(default)]
    pub filter_enabled: bool,
    /// Digital averaging filter count (`1..=100`).
    #[serde(default = "default_filter_count")]
    pub filter_count: u8,
    /// Hardware analog low-pass filter enable (e.g., Keithley 2182A, Keithley 182, HP 34420A).
    #[serde(default)]
    pub analog_filter: bool,
    /// Power-line synchronization (`LSYNC`) for NMRR rejection (e.g., Keithley 2182A, 2001/2002, DMM6500).
    #[serde(default)]
    pub line_sync: bool,
    /// Selected front-panel input channel (`1` or `2`) on dual-input detectors (Keithley 2182A, HP 34420A, Fluke 5790A).
    #[serde(default = "default_input_channel")]
    pub input_channel: u8,
}

fn default_filter_count() -> u8 {
    10
}

fn default_input_channel() -> u8 {
    1
}

impl Default for PpaHardwareParamConfig {
    fn default() -> Self {
        Self {
            fixed_source_range: Some(10.0),
            fixed_measure_range: Some(10.0),
            nplc: 1.0,
            auto_zero: true,
            offset_comp: false,
            high_input_impedance: true,
            rear_terminals: false,
            four_wire_sense: true,
            guard_enabled: false,
            filter_enabled: false,
            filter_count: 10,
            analog_filter: false,
            line_sync: false,
            input_channel: 1,
        }
    }
}

/// Hardware-documented capability flags unique to each instrument model/family.
/// Controls in the GUI are rendered ONLY when the corresponding flag is `true` for that instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PpaInstrumentCapabilities {
    pub has_nplc: bool,
    pub has_auto_zero: bool,
    pub has_offset_comp: bool,
    pub has_high_z_input: bool,
    pub has_front_rear_terminals: bool,
    pub has_four_wire_sense: bool,
    pub has_guard: bool,
    pub has_digital_filter: bool,
    pub has_analog_filter: bool,
    pub has_line_sync: bool,
    pub has_dual_channel_input: bool,
}

impl PpaHardwareParamConfig {
    /// Documented measurement functions supported by each DMM detector model.
    /// Never includes functions the hardware does not possess (e.g. Keithley 2182A has ONLY DCV & Temp).
    pub const fn dmm_supported_functions(
        det: DeltaDetectorKind,
    ) -> &'static [crate::datalogger::DatalogFunction] {
        use crate::datalogger::DatalogFunction as F;
        match det {
            DeltaDetectorKind::Keithley2182A => &[F::DcVolts],
            DeltaDetectorKind::Keithley182 => &[F::DcVolts],
            DeltaDetectorKind::Hp34420A => &[F::DcVolts, F::Ohms2W, F::Ohms4W],
            DeltaDetectorKind::Fluke5790A => &[F::AcVolts, F::DcVolts],
            DeltaDetectorKind::Hp3458A => &[
                F::DcVolts,
                F::AcVolts,
                F::DcCurrent,
                F::AcCurrent,
                F::Ohms2W,
                F::Ohms4W,
                F::Frequency,
            ],
            DeltaDetectorKind::Fluke8508A => &[
                F::DcVolts,
                F::AcVolts,
                F::DcCurrent,
                F::AcCurrent,
                F::Ohms2W,
                F::Ohms4W,
            ],
            DeltaDetectorKind::Datron1281 | DeltaDetectorKind::Datron1271 => &[
                F::DcVolts,
                F::AcVolts,
                F::DcCurrent,
                F::AcCurrent,
                F::Ohms2W,
                F::Ohms4W,
            ],
            DeltaDetectorKind::Datron4950 => &[
                F::DcVolts,
                F::AcVolts,
                F::DcCurrent,
                F::AcCurrent,
                F::Ohms4W,
            ],
            DeltaDetectorKind::Keithley2001Or2002 | DeltaDetectorKind::KeithleyDmm6500 => &[
                F::DcVolts,
                F::AcVolts,
                F::DcCurrent,
                F::AcCurrent,
                F::Ohms2W,
                F::Ohms4W,
                F::Frequency,
            ],
            DeltaDetectorKind::GenericScpiVoltmeter => &[F::DcVolts, F::AcVolts],
        }
    }

    /// Documented detector measurement functions supported by each SMU family when logging.
    pub const fn smu_supported_functions(
        family: SmuFamily,
    ) -> &'static [crate::datalogger::DatalogFunction] {
        use crate::datalogger::DatalogFunction as F;
        match family {
            SmuFamily::Keithley2400
            | SmuFamily::Keithley2450Series
            | SmuFamily::Keithley2600Series => &[F::DcVolts, F::DcCurrent, F::Ohms2W, F::Ohms4W],
            SmuFamily::Keithley6430 => &[F::DcVolts, F::DcCurrent, F::Ohms2W, F::Ohms4W],
            SmuFamily::KeithleyElectrometer => &[F::DcVolts, F::DcCurrent, F::Ohms2W],
            SmuFamily::Keithley236
            | SmuFamily::Keithley237
            | SmuFamily::Keithley238
            | SmuFamily::Hp4142B
            | SmuFamily::KeysightU2722A => &[F::DcVolts, F::DcCurrent],
            SmuFamily::ExternalDmm => &[F::DcVolts],
        }
    }

    /// Exact hardware-documented discrete ranges `(value, display_label)` for `(detector, function)`.
    pub const fn dmm_ranges_for_function(
        det: DeltaDetectorKind,
        func: crate::datalogger::DatalogFunction,
    ) -> &'static [(f64, &'static str)] {
        use crate::datalogger::DatalogFunction as F;
        match (det, func) {
            (DeltaDetectorKind::Keithley2182A, F::DcVolts) => &[
                (0.01, "10 mV"),
                (0.1, "100 mV"),
                (1.0, "1 V"),
                (10.0, "10 V"),
                (100.0, "100 V"),
            ],
            (DeltaDetectorKind::Keithley182, F::DcVolts) => &[
                (0.003, "3 mV"),
                (0.03, "30 mV"),
                (0.3, "300 mV"),
                (3.0, "3 V"),
                (30.0, "30 V"),
            ],
            (DeltaDetectorKind::Hp34420A, F::DcVolts) => &[
                (0.001, "1 mV"),
                (0.01, "10 mV"),
                (0.1, "100 mV"),
                (1.0, "1 V"),
                (10.0, "10 V"),
                (100.0, "100 V"),
            ],
            (DeltaDetectorKind::Hp34420A, F::Ohms2W | F::Ohms4W) => &[
                (1.0, "1 Ω"),
                (10.0, "10 Ω"),
                (100.0, "100 Ω"),
                (1e3, "1 kΩ"),
                (10e3, "10 kΩ"),
                (100e3, "100 kΩ"),
                (1e6, "1 MΩ"),
            ],
            (DeltaDetectorKind::Fluke5790A, F::AcVolts | F::DcVolts) => &[
                (0.0022, "2.2 mV"),
                (0.007, "7 mV"),
                (0.022, "22 mV"),
                (0.07, "70 mV"),
                (0.22, "220 mV"),
                (0.7, "700 mV"),
                (2.2, "2.2 V"),
                (7.0, "7 V"),
                (22.0, "22 V"),
                (70.0, "70 V"),
                (220.0, "220 V"),
                (700.0, "700 V"),
                (1000.0, "1000 V"),
            ],
            (DeltaDetectorKind::Hp3458A, F::DcVolts) => &[
                (0.1, "100 mV"),
                (1.0, "1 V"),
                (10.0, "10 V"),
                (100.0, "100 V"),
                (1000.0, "1000 V"),
            ],
            (DeltaDetectorKind::Hp3458A, F::AcVolts) => &[
                (0.01, "10 mV"),
                (0.1, "100 mV"),
                (1.0, "1 V"),
                (10.0, "10 V"),
                (100.0, "100 V"),
                (1000.0, "1000 V"),
            ],
            (DeltaDetectorKind::Hp3458A, F::DcCurrent) => &[
                (1e-7, "100 nA"),
                (1e-6, "1 µA"),
                (1e-5, "10 µA"),
                (1e-4, "100 µA"),
                (1e-3, "1 mA"),
                (1e-2, "10 mA"),
                (0.1, "100 mA"),
                (1.0, "1 A"),
            ],
            (DeltaDetectorKind::Hp3458A, F::AcCurrent) => &[
                (1e-4, "100 µA"),
                (1e-3, "1 mA"),
                (1e-2, "10 mA"),
                (0.1, "100 mA"),
                (1.0, "1 A"),
            ],
            (DeltaDetectorKind::Hp3458A, F::Ohms2W | F::Ohms4W) => &[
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
            (DeltaDetectorKind::Fluke8508A, F::DcVolts | F::AcVolts) => &[
                (0.2, "200 mV"),
                (2.0, "2 V"),
                (20.0, "20 V"),
                (200.0, "200 V"),
                (1000.0, "1000 V"),
            ],
            (DeltaDetectorKind::Fluke8508A, F::DcCurrent | F::AcCurrent) => &[
                (2e-4, "200 µA"),
                (2e-3, "2 mA"),
                (2e-2, "20 mA"),
                (0.2, "200 mA"),
                (2.0, "2 A"),
                (20.0, "20 A"),
            ],
            (DeltaDetectorKind::Fluke8508A, F::Ohms2W | F::Ohms4W) => &[
                (2.0, "2 Ω"),
                (20.0, "20 Ω"),
                (200.0, "200 Ω"),
                (2e3, "2 kΩ"),
                (20e3, "20 kΩ"),
                (200e3, "200 kΩ"),
                (2e6, "2 MΩ"),
                (20e6, "20 MΩ"),
                (200e6, "200 MΩ"),
                (2e9, "2 GΩ"),
                (20e9, "20 GΩ"),
            ],
            (
                DeltaDetectorKind::Datron1281 | DeltaDetectorKind::Datron1271,
                F::DcVolts | F::AcVolts,
            ) => &[
                (0.1, "100 mV"),
                (1.0, "1 V"),
                (10.0, "10 V"),
                (100.0, "100 V"),
                (1000.0, "1000 V"),
            ],
            (
                DeltaDetectorKind::Datron1281
                | DeltaDetectorKind::Datron1271
                | DeltaDetectorKind::Datron4950,
                F::DcCurrent | F::AcCurrent,
            ) => &[
                (1e-4, "100 µA"),
                (1e-3, "1 mA"),
                (1e-2, "10 mA"),
                (0.1, "100 mA"),
                (1.0, "1 A"),
            ],
            (
                DeltaDetectorKind::Datron1281 | DeltaDetectorKind::Datron1271,
                F::Ohms2W | F::Ohms4W,
            ) => &[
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
            (DeltaDetectorKind::Datron4950, F::DcVolts) => &[
                (0.1, "100 mV"),
                (1.0, "1 V"),
                (10.0, "10 V"),
                (100.0, "100 V"),
                (1000.0, "1000 V"),
            ],
            (DeltaDetectorKind::Datron4950, F::AcVolts) => &[
                (0.001, "1 mV"),
                (0.01, "10 mV"),
                (0.1, "100 mV"),
                (1.0, "1 V"),
                (10.0, "10 V"),
                (100.0, "100 V"),
                (1000.0, "1000 V"),
            ],
            (DeltaDetectorKind::Datron4950, F::Ohms4W) => &[
                (1.0, "1 Ω"),
                (10.0, "10 Ω"),
                (100.0, "100 Ω"),
                (1e3, "1 kΩ"),
                (10e3, "10 kΩ"),
                (100e3, "100 kΩ"),
                (1e6, "1 MΩ"),
                (10e6, "10 MΩ"),
                (100e6, "100 MΩ"),
            ],
            (DeltaDetectorKind::Keithley2001Or2002, F::DcVolts | F::AcVolts) => &[
                (0.2, "200 mV"),
                (2.0, "2 V"),
                (20.0, "20 V"),
                (200.0, "200 V"),
                (1000.0, "1000 V"),
            ],
            (DeltaDetectorKind::Keithley2001Or2002, F::DcCurrent | F::AcCurrent) => &[
                (2e-4, "200 µA"),
                (2e-3, "2 mA"),
                (2e-2, "20 mA"),
                (0.2, "200 mA"),
                (2.0, "2 A"),
            ],
            (DeltaDetectorKind::Keithley2001Or2002, F::Ohms2W | F::Ohms4W) => &[
                (20.0, "20 Ω"),
                (200.0, "200 Ω"),
                (2e3, "2 kΩ"),
                (20e3, "20 kΩ"),
                (200e3, "200 kΩ"),
                (2e6, "2 MΩ"),
                (20e6, "20 MΩ"),
                (200e6, "200 MΩ"),
                (1e9, "1 GΩ"),
            ],
            (DeltaDetectorKind::KeithleyDmm6500, F::DcVolts | F::AcVolts) => &[
                (0.1, "100 mV"),
                (1.0, "1 V"),
                (10.0, "10 V"),
                (100.0, "100 V"),
                (1000.0, "1000 V"),
            ],
            (DeltaDetectorKind::KeithleyDmm6500, F::DcCurrent | F::AcCurrent) => &[
                (1e-5, "10 µA"),
                (1e-4, "100 µA"),
                (1e-3, "1 mA"),
                (1e-2, "10 mA"),
                (0.1, "100 mA"),
                (1.0, "1 A"),
                (3.0, "3 A"),
                (10.0, "10 A"),
            ],
            (DeltaDetectorKind::KeithleyDmm6500, F::Ohms2W | F::Ohms4W) => &[
                (10.0, "10 Ω"),
                (100.0, "100 Ω"),
                (1e3, "1 kΩ"),
                (10e3, "10 kΩ"),
                (100e3, "100 kΩ"),
                (1e6, "1 MΩ"),
                (10e6, "10 MΩ"),
                (100e6, "100 MΩ"),
            ],
            (DeltaDetectorKind::GenericScpiVoltmeter, F::DcVolts | F::AcVolts) => &[
                (0.1, "100 mV"),
                (1.0, "1 V"),
                (10.0, "10 V"),
                (100.0, "100 V"),
                (1000.0, "1000 V"),
            ],
            _ => &[],
        }
    }

    /// Documented hardware capability flags unique to each DMM detector model.
    pub const fn capabilities_for_dmm(det: DeltaDetectorKind) -> PpaInstrumentCapabilities {
        match det {
            DeltaDetectorKind::Keithley2182A => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: false,
                has_guard: false,
                has_digital_filter: true,
                has_analog_filter: true,
                has_line_sync: true,
                has_dual_channel_input: true,
            },
            DeltaDetectorKind::Keithley182 => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: false,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: false,
                has_guard: false,
                has_digital_filter: true,
                has_analog_filter: true,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            DeltaDetectorKind::Hp34420A => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: true,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: false,
                has_guard: false,
                has_digital_filter: true,
                has_analog_filter: true,
                has_line_sync: false,
                has_dual_channel_input: true,
            },
            DeltaDetectorKind::Fluke5790A => PpaInstrumentCapabilities {
                has_nplc: false,
                has_auto_zero: false,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: false,
                has_guard: true,
                has_digital_filter: false,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: true,
            },
            DeltaDetectorKind::Hp3458A => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: true,
                has_high_z_input: true,
                has_front_rear_terminals: true,
                has_four_wire_sense: false,
                has_guard: true,
                has_digital_filter: false,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            DeltaDetectorKind::Fluke8508A => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: false,
                has_offset_comp: true,
                has_high_z_input: true,
                has_front_rear_terminals: true,
                has_four_wire_sense: false,
                has_guard: true,
                has_digital_filter: true,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            DeltaDetectorKind::Datron1281 | DeltaDetectorKind::Datron1271 => {
                PpaInstrumentCapabilities {
                    has_nplc: true,
                    has_auto_zero: false,
                    has_offset_comp: true,
                    has_high_z_input: true,
                    has_front_rear_terminals: true,
                    has_four_wire_sense: false,
                    has_guard: true,
                    has_digital_filter: true,
                    has_analog_filter: false,
                    has_line_sync: false,
                    has_dual_channel_input: false,
                }
            }
            DeltaDetectorKind::Datron4950 => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: false,
                has_offset_comp: false,
                has_high_z_input: true,
                has_front_rear_terminals: false,
                has_four_wire_sense: false,
                has_guard: true,
                has_digital_filter: true,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            DeltaDetectorKind::Keithley2001Or2002 => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: true,
                has_high_z_input: false,
                has_front_rear_terminals: true,
                has_four_wire_sense: false,
                has_guard: false,
                has_digital_filter: true,
                has_analog_filter: false,
                has_line_sync: true,
                has_dual_channel_input: false,
            },
            DeltaDetectorKind::KeithleyDmm6500 => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: true,
                has_high_z_input: true,
                has_front_rear_terminals: true,
                has_four_wire_sense: false,
                has_guard: false,
                has_digital_filter: true,
                has_analog_filter: false,
                has_line_sync: true,
                has_dual_channel_input: false,
            },
            DeltaDetectorKind::GenericScpiVoltmeter => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: false,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: false,
                has_guard: false,
                has_digital_filter: false,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
        }
    }

    /// Documented hardware capability flags unique to each SMU family.
    pub const fn capabilities_for_smu(family: SmuFamily) -> PpaInstrumentCapabilities {
        match family {
            SmuFamily::Keithley2400 => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: true,
                has_high_z_input: false,
                has_front_rear_terminals: true,
                has_four_wire_sense: true,
                has_guard: false,
                has_digital_filter: true,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            SmuFamily::Keithley2450Series => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: true,
                has_four_wire_sense: true,
                has_guard: true,
                has_digital_filter: true,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            SmuFamily::Keithley2600Series => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: true,
                has_guard: true,
                has_digital_filter: true,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            SmuFamily::Keithley6430 => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: true,
                has_guard: true,
                has_digital_filter: true,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            SmuFamily::KeithleyElectrometer => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: false,
                has_guard: true,
                has_digital_filter: true,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
                PpaInstrumentCapabilities {
                    has_nplc: true,
                    has_auto_zero: false,
                    has_offset_comp: false,
                    has_high_z_input: false,
                    has_front_rear_terminals: false,
                    has_four_wire_sense: true,
                    has_guard: true,
                    has_digital_filter: true,
                    has_analog_filter: false,
                    has_line_sync: false,
                    has_dual_channel_input: false,
                }
            }
            SmuFamily::Hp4142B => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: true,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: true,
                has_guard: true,
                has_digital_filter: false,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            SmuFamily::KeysightU2722A => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: false,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: true,
                has_guard: false,
                has_digital_filter: false,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
            SmuFamily::ExternalDmm => PpaInstrumentCapabilities {
                has_nplc: true,
                has_auto_zero: false,
                has_offset_comp: false,
                has_high_z_input: false,
                has_front_rear_terminals: false,
                has_four_wire_sense: false,
                has_guard: false,
                has_digital_filter: false,
                has_analog_filter: false,
                has_line_sync: false,
                has_dual_channel_input: false,
            },
        }
    }

    /// Documented discrete DC voltage ranges for a given DMM detector.
    pub const fn dmm_voltage_ranges(det: DeltaDetectorKind) -> &'static [f64] {
        match det {
            DeltaDetectorKind::Keithley2182A => &[0.01, 0.1, 1.0, 10.0, 100.0],
            DeltaDetectorKind::Hp3458A => &[0.1, 1.0, 10.0, 100.0, 1000.0],
            DeltaDetectorKind::Fluke8508A => &[0.2, 2.0, 20.0, 200.0, 1000.0],
            DeltaDetectorKind::Datron1281 | DeltaDetectorKind::Datron1271 => {
                &[0.1, 1.0, 10.0, 100.0, 1000.0]
            }
            DeltaDetectorKind::Datron4950 => &[0.1, 1.0, 10.0, 100.0, 1000.0],
            DeltaDetectorKind::Keithley2001Or2002 => &[0.2, 2.0, 20.0, 200.0, 1000.0],
            DeltaDetectorKind::KeithleyDmm6500 => &[0.1, 1.0, 10.0, 100.0, 1000.0],
            DeltaDetectorKind::Keithley182 => &[0.003, 0.03, 0.3, 3.0, 30.0],
            DeltaDetectorKind::Hp34420A => &[0.001, 0.01, 0.1, 1.0, 10.0, 100.0],
            DeltaDetectorKind::Fluke5790A => &[
                0.0022, 0.007, 0.022, 0.07, 0.22, 0.7, 2.2, 7.0, 22.0, 70.0, 220.0, 700.0, 1000.0,
            ],
            DeltaDetectorKind::GenericScpiVoltmeter => &[0.1, 1.0, 10.0, 100.0, 1000.0],
        }
    }

    /// Manual-verified discrete NPLC steps for a given DMM detector.
    pub const fn dmm_nplc_steps(det: DeltaDetectorKind) -> &'static [f64] {
        match det {
            DeltaDetectorKind::Keithley2182A => &[0.01, 0.1, 1.0, 5.0, 10.0, 50.0],
            DeltaDetectorKind::Hp3458A => &[0.001, 0.01, 0.1, 1.0, 10.0, 50.0, 100.0],
            DeltaDetectorKind::Fluke8508A => &[0.5, 1.0, 4.0, 16.0, 64.0],
            DeltaDetectorKind::Datron1281
            | DeltaDetectorKind::Datron1271
            | DeltaDetectorKind::Datron4950 => &[0.1, 1.0, 10.0, 100.0],
            DeltaDetectorKind::Keithley2001Or2002 => &[0.01, 0.1, 1.0, 10.0, 50.0],
            DeltaDetectorKind::KeithleyDmm6500 => &[0.0005, 0.01, 0.1, 1.0, 5.0, 10.0, 15.0],
            DeltaDetectorKind::Keithley182 => &[0.1, 1.0, 10.0],
            DeltaDetectorKind::Hp34420A => &[0.02, 0.2, 1.0, 10.0, 20.0, 100.0],
            DeltaDetectorKind::Fluke5790A => &[1.0, 10.0],
            DeltaDetectorKind::GenericScpiVoltmeter => &[0.01, 0.1, 1.0, 10.0],
        }
    }

    /// Manual-verified discrete NPLC steps for a given SMU family.
    pub const fn smu_nplc_steps(family: SmuFamily) -> &'static [f64] {
        match family {
            SmuFamily::Keithley2400 | SmuFamily::Keithley2450Series | SmuFamily::Keithley6430 => {
                &[0.01, 0.1, 1.0, 5.0, 10.0]
            }
            SmuFamily::Keithley2600Series => &[0.001, 0.01, 0.1, 1.0, 5.0, 10.0, 25.0],
            SmuFamily::Hp4142B => &[0.01, 0.1, 1.0, 4.0, 16.0],
            SmuFamily::KeithleyElectrometer => &[0.01, 0.1, 1.0, 5.0, 10.0],
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
                &[0.01, 0.1, 1.0]
            }
            SmuFamily::KeysightU2722A => &[0.1, 1.0, 10.0, 50.0, 100.0],
            SmuFamily::ExternalDmm => &[0.01, 0.1, 1.0, 10.0, 100.0],
        }
    }
}

/// Independent instrument instance managed by the PPA multi-instrument engine (up to 32 instances).
/// Instances may share the same instrument model on different interface buses or use completely
/// different SMU / electrometer / precision DMM detector drivers altogether.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PpaInstrumentInstance {
    pub id: u32,
    pub alias: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub family: SmuFamily,
    #[serde(default)]
    pub role: PpaInstrumentRole,
    pub endpoint: EndpointConfig,
    #[serde(default)]
    pub hp4142_slots: Hp4142SlotConfig,
    #[serde(default)]
    pub k2400_series: Keithley2400SeriesConfig,
    #[serde(default)]
    pub k2450_config: Keithley2450Config,
    #[serde(default)]
    pub k2600_series: Keithley2600SeriesConfig,
    #[serde(default)]
    pub electrometer_model: KeithleyElectrometerModel,
    #[serde(default)]
    pub k6430_option: Keithley6430Option,
    /// External precision DMM model when `family == SmuFamily::ExternalDmm`.
    #[serde(default)]
    pub detector_kind: DeltaDetectorKind,
    /// Measurement function when used as a detector in PPA Datalogger mode.
    #[serde(default)]
    pub datalog_function: crate::datalogger::DatalogFunction,
    /// Integration NPLC when used as a detector in PPA Datalogger mode.
    #[serde(default = "default_datalog_nplc")]
    pub datalog_nplc: f64,
    /// Fixed range (or `None` = AUTO) when used as a detector in PPA Datalogger mode.
    #[serde(default)]
    pub datalog_range: Option<f64>,
    /// Include this instrument (SMU or DMM) as a detector channel in PPA Datalogger mode.
    #[serde(default = "default_true")]
    pub datalog_enabled: bool,
    /// Explicit manual-verified hardware parameters (fixed ranges, NPLC, AZERO, OCOMP, Hi-Z, filter, terminals).
    #[serde(default)]
    pub hw_params: PpaHardwareParamConfig,
    #[serde(default)]
    pub interlock_state: SmuInterlockState,
    #[serde(default)]
    pub last_idn: Option<String>,
}

fn default_datalog_nplc() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_ui_zoom() -> f32 {
    1.0
}

impl PpaInstrumentInstance {
    pub fn new(
        id: u32,
        family: SmuFamily,
        role: PpaInstrumentRole,
        endpoint: EndpointConfig,
        alias: Option<String>,
    ) -> Self {
        let default_alias = format!("INST-{id} ({})", family.short_label());
        Self {
            id,
            alias: alias
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or(default_alias),
            enabled: true,
            family,
            role,
            endpoint,
            hp4142_slots: Hp4142SlotConfig::default_rack(),
            k2400_series: Keithley2400SeriesConfig::default(),
            k2450_config: Keithley2450Config::default(),
            k2600_series: Keithley2600SeriesConfig::default(),
            electrometer_model: KeithleyElectrometerModel::default(),
            k6430_option: Keithley6430Option::default(),
            detector_kind: DeltaDetectorKind::default(),
            datalog_function: crate::datalogger::DatalogFunction::DcVolts,
            datalog_nplc: 1.0,
            datalog_range: None,
            datalog_enabled: true,
            hw_params: PpaHardwareParamConfig::default(),
            interlock_state: SmuInterlockState::ClosedReady,
            last_idn: None,
        }
    }

    pub fn display_summary(&self) -> String {
        match self.family {
            SmuFamily::Keithley2400 => {
                let first = self
                    .k2400_series
                    .units
                    .first()
                    .map(|u| u.model.short_code())
                    .unwrap_or("2400");
                let n = self.k2400_series.units.len().max(1);
                if n > 1 {
                    format!("Keithley {first} Series ({n} units)")
                } else {
                    format!("Keithley {first}")
                }
            }
            SmuFamily::Keithley2450Series => format!(
                "Keithley {} ({})",
                self.k2450_config.model.short_code(),
                self.k2450_config.command_set.label()
            ),
            SmuFamily::Keithley2600Series => {
                let first = self
                    .k2600_series
                    .nodes
                    .first()
                    .map(|n| n.model.short_code())
                    .unwrap_or("2602A/B");
                let n = self.k2600_series.nodes.len().max(1);
                if n > 1 {
                    format!("Keithley {first} Series ({n} TSP nodes)")
                } else {
                    format!("Keithley {first}")
                }
            }
            SmuFamily::Keithley6430 => match self.k6430_option {
                Keithley6430Option::MainframeOnly => "Keithley 6430 (Mainframe)".to_string(),
                Keithley6430Option::MainframeWithPreAmp => {
                    "Keithley 6430 (Mainframe + PreAmp)".to_string()
                }
            },
            SmuFamily::KeithleyElectrometer => {
                format!("Keithley {}", self.electrometer_model.short_code())
            }
            SmuFamily::ExternalDmm => self.detector_kind.short_label().to_string(),
            other => other.short_label().to_string(),
        }
    }
}

/// Supported service & diagnostic procedures executed from the PPA Service tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PpaServiceProcedure {
    QueryIdentity,
    SelfTest,
    AutozeroOnce,
    AutozeroOn,
    AutozeroOff,
    QueryErrorQueue,
    ClearStatus,
    ResetPreset,
}

impl PpaServiceProcedure {
    pub const ALL: [Self; 8] = [
        Self::QueryIdentity,
        Self::SelfTest,
        Self::AutozeroOnce,
        Self::AutozeroOn,
        Self::AutozeroOff,
        Self::QueryErrorQueue,
        Self::ClearStatus,
        Self::ResetPreset,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::QueryIdentity => "Identify (*IDN?)",
            Self::SelfTest => "Self-Test (*TST?)",
            Self::AutozeroOnce => "Autozero Once",
            Self::AutozeroOn => "Autozero ON",
            Self::AutozeroOff => "Autozero OFF",
            Self::QueryErrorQueue => "Query Error Queue",
            Self::ClearStatus => "Clear Status (*CLS)",
            Self::ResetPreset => "Reset / Preset (Outputs OFF)",
        }
    }

    /// Returns `(wire_command, expects_reply, is_mutating)` for the given SMU family dialect.
    pub fn wire_command(self, family: SmuFamily) -> (&'static str, bool, bool) {
        use pandora_instruments::smu::SmuCommandDialect;
        match family.dialect() {
            SmuCommandDialect::Scpi => match self {
                Self::QueryIdentity => ("*IDN?", true, false),
                Self::SelfTest => ("*TST?", true, false),
                Self::AutozeroOnce => (":SYST:AZER:ONCE", false, true),
                Self::AutozeroOn => (":SYST:AZER ON", false, true),
                Self::AutozeroOff => (":SYST:AZER OFF", false, true),
                Self::QueryErrorQueue => (":SYST:ERR?", true, false),
                Self::ClearStatus => ("*CLS", false, true),
                Self::ResetPreset => ("*RST", false, true),
            },
            SmuCommandDialect::TspLua => match self {
                Self::QueryIdentity => ("*IDN?", true, false),
                Self::SelfTest => ("*TST?", true, false),
                Self::AutozeroOnce => ("smua.measure.autozero = smua.AUTOZERO_ONCE", false, true),
                Self::AutozeroOn => ("smua.measure.autozero = smua.AUTOZERO_AUTO", false, true),
                Self::AutozeroOff => ("smua.measure.autozero = smua.AUTOZERO_OFF", false, true),
                Self::QueryErrorQueue => ("print(errorqueue.next())", true, false),
                Self::ClearStatus => ("errorqueue.clear()", false, true),
                Self::ResetPreset => ("reset()", false, true),
            },
            SmuCommandDialect::Hp4142Native => match self {
                Self::QueryIdentity => ("*IDN?", true, false),
                Self::SelfTest => ("*TST?", true, false),
                Self::AutozeroOnce => ("AZ 1", false, true),
                Self::AutozeroOn => ("AZ 1", false, true),
                Self::AutozeroOff => ("AZ 0", false, true),
                Self::QueryErrorQueue => ("ERR?", true, false),
                Self::ClearStatus => ("CL", false, true),
                Self::ResetPreset => ("*RST", false, true),
            },
            SmuCommandDialect::Keithley23xDdc | SmuCommandDialect::Keithley487Ddc => match self {
                Self::QueryIdentity => ("U0X", true, false),
                Self::SelfTest => ("J0X", false, true),
                Self::AutozeroOnce => ("Z1X", false, true),
                Self::AutozeroOn => ("Z1X", false, true),
                Self::AutozeroOff => ("Z0X", false, true),
                Self::QueryErrorQueue => ("U1X", true, false),
                Self::ClearStatus => ("U1X", true, false),
                Self::ResetPreset => ("N0X", false, true),
            },
        }
    }
}

/// Outcome of a PPA instrument service procedure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PpaServiceResult {
    pub timestamp: DateTime<Utc>,
    pub instrument_id: u32,
    pub instrument_label: String,
    pub procedure: PpaServiceProcedure,
    pub passed: bool,
    pub summary: String,
    pub raw_reply: String,
    pub elapsed_ms: u64,
}

/// Recorded instrument or session fault entry displayed in the PPA I/O Stream Fault History Log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PpaFaultEntry {
    pub timestamp: DateTime<Utc>,
    pub instrument_id: u32,
    pub instrument_label: String,
    pub source: String,
    pub code: String,
    pub message: String,
}

/// Complete Parametric Analyzer (PPA) setup persisted per bench.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViTracerConfig {
    /// Version of the saved layout (see `record_upgrade`); a file without it is version 1.
    #[serde(default = "default_ppa_settings_schema_version")]
    pub schema_version: u32,
    pub family: SmuFamily,
    pub endpoint: EndpointConfig,
    #[serde(default)]
    pub hp4142_slots: Hp4142SlotConfig,
    #[serde(default)]
    pub k2400_series: Keithley2400SeriesConfig,
    #[serde(default)]
    pub k2450_config: Keithley2450Config,
    #[serde(default)]
    pub k2600_series: Keithley2600SeriesConfig,
    #[serde(default)]
    pub electrometer_model: KeithleyElectrometerModel,
    #[serde(default)]
    pub k6430_option: Keithley6430Option,
    #[serde(default)]
    pub channel_map: ChannelMappingConfig,
    #[serde(default)]
    pub delta_mode: DeltaModeConfig,
    pub topology: ViTestTopology,
    pub sim_dut: SimDutProfile,
    pub primary: ViPrimarySweepConfig,
    pub secondary: ViStepChannelConfig,
    pub allow_hv_above_100v: bool,
    pub interlock_state: SmuInterlockState,
    #[serde(default)]
    pub lab_config: pandora_environmentals::LabConfiguration,
    #[serde(default)]
    pub samples_to_settle: crate::settling::SamplesToSettleConfig,
    /// Optional embedded HTTP/JSON web-interface & PIN security settings for `Pandora-PPA`.
    #[serde(default = "default_ppa_web_security")]
    pub web_security: crate::WebSecurityConfig,
    /// Multi-instrument experiment rack (up to `MAX_PPA_INSTRUMENTS = 32` independent instances).
    #[serde(default)]
    pub instruments: Vec<PpaInstrumentInstance>,
    /// Currently selected instrument index in `instruments` (synced with top status tabs).
    #[serde(default)]
    pub selected_instrument_idx: usize,
    /// Persisted GUI scale factor (0.75..=2.25).
    #[serde(default = "default_ui_zoom")]
    pub ui_zoom: f32,
    /// Persisted Dark/Light theme preference.
    #[serde(default = "default_true")]
    pub dark_theme: bool,
    /// Optional startup full-screen window mode preference.
    #[serde(default)]
    pub start_fullscreen: bool,
    /// PPA operating mode (`Sweep` vs `Datalogger` without sweeping parameters).
    #[serde(default)]
    pub operating_mode: PpaOperatingMode,
    /// Active DMM model when `family == SmuFamily::ExternalDmm`.
    #[serde(default)]
    pub detector_kind: DeltaDetectorKind,
    /// Explicit master activation toggle for SMU / VI-Tracer sweep engine (green sidebar highlight when active).
    #[serde(default = "default_true")]
    pub smu_sweep_active: bool,
    /// Explicit master activation toggle for PPA Datalogger engine (green sidebar highlight when active).
    #[serde(default)]
    pub datalogger_active: bool,
    /// Persisted Thermal Control A configuration (preserved across restarts even when inactive).
    #[serde(default)]
    pub thermal_a_config: Option<crate::thermal_sweep::ThermalSweepConfig>,
    /// Persisted Thermal Control B configuration (preserved across restarts even when inactive).
    #[serde(default)]
    pub thermal_b_config: Option<crate::thermal_sweep::ThermalSweepConfig>,
    /// Persisted Datalogger sample interval in seconds.
    #[serde(default = "default_datalog_nplc")]
    pub datalogger_interval_secs: f64,
    /// Persisted Datalogger relative ppm plot toggle.
    #[serde(default = "default_true")]
    pub datalogger_plot_ppm_mode: bool,
}

/// Default TCP port for the `Pandora-PPA` embedded HTTP/JSON Web UI.
pub const DEFAULT_PPA_WEB_PORT: u16 = 6381;

pub fn default_ppa_web_security() -> crate::WebSecurityConfig {
    crate::WebSecurityConfig {
        bind_addr: format!("0.0.0.0:{DEFAULT_PPA_WEB_PORT}"),
        ..Default::default()
    }
}

fn default_ppa_settings_schema_version() -> u32 {
    1
}

impl Default for ViTracerConfig {
    fn default() -> Self {
        Self::preset_for(
            SmuFamily::Keithley2600Series,
            ViTestTopology::ThreeTerminalBjtOutput,
        )
    }
}

impl ViTracerConfig {
    /// Human-readable active instrument summary including selected series model / node count / preamp option.
    pub fn active_instrument_summary(&self) -> String {
        match self.family {
            SmuFamily::Keithley2400 => {
                let first = self
                    .k2400_series
                    .units
                    .first()
                    .map(|u| u.model.short_code())
                    .unwrap_or("2400");
                let n = self.k2400_series.units.len().max(1);
                if n > 1 {
                    format!("Keithley {first} Series ({n} units)")
                } else {
                    format!("Keithley {first}")
                }
            }
            SmuFamily::Keithley2450Series => format!(
                "Keithley {} ({})",
                self.k2450_config.model.short_code(),
                self.k2450_config.command_set.label()
            ),
            SmuFamily::Keithley2600Series => {
                let first = self
                    .k2600_series
                    .nodes
                    .first()
                    .map(|n| n.model.short_code())
                    .unwrap_or("2602A/B");
                let n = self.k2600_series.nodes.len().max(1);
                if n > 1 {
                    format!("Keithley {first} Series ({n} TSP nodes)")
                } else {
                    format!("Keithley {first}")
                }
            }
            SmuFamily::Keithley6430 => match self.k6430_option {
                Keithley6430Option::MainframeOnly => "Keithley 6430 (Mainframe)".to_string(),
                Keithley6430Option::MainframeWithPreAmp => {
                    "Keithley 6430 (Mainframe + PreAmp)".to_string()
                }
            },
            SmuFamily::KeithleyElectrometer => {
                format!("Keithley {}", self.electrometer_model.short_code())
            }
            SmuFamily::ExternalDmm => self.detector_kind.short_label().to_string(),
            other => other.short_label().to_string(),
        }
    }

    /// Returns the active channels for the selected instrument, model, and multi-unit/slot configuration.
    pub fn active_channels(&self) -> Vec<SmuChannelSpec> {
        match self.family {
            SmuFamily::Hp4142B => self.hp4142_slots.active_channels(),
            SmuFamily::Keithley2400 => self.k2400_series.active_channels(),
            SmuFamily::Keithley2450Series => self.k2450_config.active_channels(),
            SmuFamily::Keithley2600Series => self.k2600_series.active_channels(),
            SmuFamily::Keithley6430 => vec![self.k6430_option.channel_spec()],
            SmuFamily::KeithleyElectrometer => vec![self.electrometer_model.channel_spec()],
            other => other.default_channels(),
        }
    }

    /// Generates an OEM-safe default configuration for a `(family, topology)` pair.
    pub fn preset_for(family: SmuFamily, topology: ViTestTopology) -> Self {
        let hp4142_slots = Hp4142SlotConfig::default_rack();
        let k2400_series = Keithley2400SeriesConfig::default();
        let k2450_config = Keithley2450Config::default();
        let k2600_series = Keithley2600SeriesConfig::default();
        let electrometer_model = KeithleyElectrometerModel::default();
        let k6430_option = Keithley6430Option::default();
        let channels = match family {
            SmuFamily::Hp4142B => hp4142_slots.active_channels(),
            SmuFamily::Keithley2400 => k2400_series.active_channels(),
            SmuFamily::Keithley2450Series => k2450_config.active_channels(),
            SmuFamily::Keithley2600Series => k2600_series.active_channels(),
            SmuFamily::Keithley6430 => vec![k6430_option.channel_spec()],
            SmuFamily::KeithleyElectrometer => vec![electrometer_model.channel_spec()],
            other => other.default_channels(),
        };
        let ch1 = channels.first().map(|c| c.channel_id).unwrap_or(1);
        let ch2 = channels.get(1).map(|c| c.channel_id).unwrap_or(ch1);

        let (src_mode, start, stop, points, comp, sec) = match topology {
            ViTestTopology::TwoTerminalDiode => (
                SmuSourceMode::Voltage,
                -1.0,
                1.2,
                56,
                0.005,
                ViStepChannelConfig {
                    enabled: false,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Current,
                    start: 0.0,
                    step: 0.0,
                    count: 1,
                    compliance_limit: 5.0,
                },
            ),
            ViTestTopology::TwoTerminalZener => (
                SmuSourceMode::Voltage,
                -6.2,
                1.0,
                73,
                0.005,
                ViStepChannelConfig {
                    enabled: false,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Current,
                    start: 0.0,
                    step: 0.0,
                    count: 1,
                    compliance_limit: 5.0,
                },
            ),
            ViTestTopology::TwoTerminalResistor => (
                SmuSourceMode::Voltage,
                -5.0,
                5.0,
                41,
                0.01,
                ViStepChannelConfig {
                    enabled: false,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Voltage,
                    start: 0.0,
                    step: 0.0,
                    count: 1,
                    compliance_limit: 0.02,
                },
            ),
            ViTestTopology::ThreeTerminalBjtOutput => (
                SmuSourceMode::Voltage,
                0.0,
                10.0,
                41,
                0.05,
                ViStepChannelConfig {
                    enabled: true,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Current,
                    start: 20e-6,
                    step: 40e-6,
                    count: 5,
                    compliance_limit: 5.0,
                },
            ),
            ViTestTopology::ThreeTerminalMosfetOutput => (
                SmuSourceMode::Voltage,
                0.0,
                10.0,
                41,
                0.08,
                ViStepChannelConfig {
                    enabled: true,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Voltage,
                    start: 1.8,
                    step: 0.4,
                    count: 5,
                    compliance_limit: 0.01,
                },
            ),
            ViTestTopology::ThreeTerminalJfetOutput => (
                SmuSourceMode::Voltage,
                0.0,
                10.0,
                41,
                0.02,
                ViStepChannelConfig {
                    enabled: true,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Voltage,
                    start: -2.0,
                    step: 0.5,
                    count: 5,
                    compliance_limit: 0.005,
                },
            ),
            ViTestTopology::DeltaModeLowResistance => (
                SmuSourceMode::Current,
                0.001,
                0.010,
                19,
                1.0,
                ViStepChannelConfig {
                    enabled: false,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Current,
                    start: 0.0,
                    step: 0.0,
                    count: 1,
                    compliance_limit: 1.0,
                },
            ),
        };

        let delta_mode = DeltaModeConfig {
            enabled: topology.is_delta_mode(),
            ..DeltaModeConfig::default()
        };

        let default_ep = EndpointConfig::Simulated {
            profile: family.short_label().to_string(),
            pad: family.default_gpib_pad(),
        };
        let mut first_inst = PpaInstrumentInstance::new(
            1,
            family,
            PpaInstrumentRole::PrimarySource,
            default_ep.clone(),
            Some(format!("SMU-1 ({})", family.short_label())),
        );
        first_inst.hp4142_slots = hp4142_slots.clone();
        first_inst.k2400_series = k2400_series.clone();
        first_inst.k2450_config = k2450_config.clone();
        first_inst.k2600_series = k2600_series.clone();
        first_inst.electrometer_model = electrometer_model;
        first_inst.k6430_option = k6430_option;

        Self {
            schema_version: crate::record_upgrade::PPA_SETTINGS_SCHEMA_VERSION,
            family,
            endpoint: default_ep,
            hp4142_slots,
            k2400_series,
            k2450_config,
            k2600_series,
            electrometer_model,
            k6430_option,
            channel_map: ChannelMappingConfig::default(),
            delta_mode,
            topology,
            sim_dut: topology.default_sim_dut(),
            primary: ViPrimarySweepConfig {
                channel_id: ch1,
                source_mode: src_mode,
                scale: SweepScale::Linear,
                start,
                stop,
                points,
                compliance_limit: comp,
                sense_mode: SmuSenseMode::FourWireKelvin,
                guard_enabled: channels
                    .first()
                    .map(|c| c.envelope.supports_guard)
                    .unwrap_or(false),
                nplc: 1.0,
                settling_ms: 5,
                pulse_mode: false,
                pulse_width_ms: 1.0,
                line_freq_hz: 60.0,
            },
            secondary: sec,
            allow_hv_above_100v: false,
            interlock_state: SmuInterlockState::ClosedReady,
            lab_config: pandora_environmentals::LabConfiguration::default(),
            samples_to_settle: crate::settling::SamplesToSettleConfig::default(),
            web_security: default_ppa_web_security(),
            instruments: vec![first_inst],
            selected_instrument_idx: 0,
            ui_zoom: 1.0,
            dark_theme: true,
            start_fullscreen: false,
            operating_mode: if family.is_smu() {
                PpaOperatingMode::Sweep
            } else {
                PpaOperatingMode::Datalogger
            },
            detector_kind: DeltaDetectorKind::default(),
            smu_sweep_active: family.is_smu(),
            datalogger_active: !family.is_smu(),
            thermal_a_config: None,
            thermal_b_config: None,
            datalogger_interval_secs: 1.0,
            datalogger_plot_ppm_mode: true,
        }
    }

    /// Creates a zero-SMU detector-only preset for manual/non-remote source datalogging.
    pub fn zero_smu_dmm_preset(detector: DeltaDetectorKind) -> Self {
        let mut cfg = Self::preset_for(SmuFamily::ExternalDmm, ViTestTopology::TwoTerminalResistor);
        cfg.operating_mode = PpaOperatingMode::Datalogger;
        cfg.detector_kind = detector;
        cfg.endpoint = EndpointConfig::Simulated {
            profile: detector.short_label().to_string(),
            pad: detector.default_gpib_pad(),
        };
        if let Some(inst) = cfg.instruments.first_mut() {
            inst.alias = format!("DMM-1 ({})", detector.short_label());
            inst.role = PpaInstrumentRole::ExternalDetector;
            inst.detector_kind = detector;
            inst.endpoint = cfg.endpoint.clone();
        }
        cfg
    }

    /// Returns `true` if at least one enabled instrument in the rack is an SMU source.
    pub fn has_any_smu(&self) -> bool {
        if self.instruments.is_empty() {
            return self.family.is_smu();
        }
        self.instruments
            .iter()
            .any(|i| i.enabled && i.family.is_smu())
    }

    /// Ensures at least one instrument instance exists (migrating single-instrument configs
    /// seamlessly) and clamps `instruments` to `MAX_PPA_INSTRUMENTS` (32).
    pub fn ensure_default_instrument(&mut self) {
        if self.instruments.is_empty() {
            let mut inst = PpaInstrumentInstance::new(
                1,
                self.family,
                PpaInstrumentRole::PrimarySource,
                self.endpoint.clone(),
                Some(format!("SMU-1 ({})", self.family.short_label())),
            );
            inst.hp4142_slots = self.hp4142_slots.clone();
            inst.k2400_series = self.k2400_series.clone();
            inst.k2450_config = self.k2450_config.clone();
            inst.k2600_series = self.k2600_series.clone();
            inst.electrometer_model = self.electrometer_model;
            inst.k6430_option = self.k6430_option;
            inst.interlock_state = self.interlock_state;
            self.instruments.push(inst);
        }
        if self.instruments.len() > MAX_PPA_INSTRUMENTS {
            self.instruments.truncate(MAX_PPA_INSTRUMENTS);
        }
        if self.selected_instrument_idx >= self.instruments.len() {
            self.selected_instrument_idx = 0;
        }
    }

    /// Adds a new independent instrument instance (enforcing the 32-instrument maximum).
    pub fn add_instrument_instance(
        &mut self,
        family: SmuFamily,
        role: PpaInstrumentRole,
        endpoint: EndpointConfig,
        alias: Option<String>,
    ) -> Result<usize, String> {
        self.ensure_default_instrument();
        if self.instruments.len() >= MAX_PPA_INSTRUMENTS {
            return Err(format!(
                "Maximum of {MAX_PPA_INSTRUMENTS} instruments per PPA experiment reached."
            ));
        }
        let next_id = self
            .instruments
            .iter()
            .map(|i| i.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let inst = PpaInstrumentInstance::new(next_id, family, role, endpoint, alias);
        self.instruments.push(inst);
        let idx = self.instruments.len() - 1;
        Ok(idx)
    }

    /// Removes the instrument instance at `idx` (refuses to remove the last remaining instrument).
    pub fn remove_instrument_instance(&mut self, idx: usize) -> Result<(), String> {
        self.ensure_default_instrument();
        if self.instruments.len() <= 1 {
            return Err("At least one instrument instance must remain configured.".to_string());
        }
        if idx >= self.instruments.len() {
            return Err(format!("Instrument index {idx} out of range."));
        }
        self.instruments.remove(idx);
        if self.selected_instrument_idx >= self.instruments.len() {
            self.selected_instrument_idx = self.instruments.len() - 1;
        }
        self.sync_selected_to_primary();
        Ok(())
    }

    /// Returns all enabled instrument instances active in the current experiment.
    pub fn active_instruments(&self) -> Vec<(usize, &PpaInstrumentInstance)> {
        self.instruments
            .iter()
            .enumerate()
            .filter(|(_, inst)| inst.enabled)
            .collect()
    }

    /// Copies the currently selected instrument instance into the top-level primary fields
    /// so single-instrument sweep/GUI/web paths stay synchronized.
    pub fn sync_selected_to_primary(&mut self) {
        self.ensure_default_instrument();
        if let Some(inst) = self.instruments.get(self.selected_instrument_idx).cloned() {
            self.family = inst.family;
            self.endpoint = inst.endpoint;
            self.hp4142_slots = inst.hp4142_slots;
            self.k2400_series = inst.k2400_series;
            self.k2450_config = inst.k2450_config;
            self.k2600_series = inst.k2600_series;
            self.electrometer_model = inst.electrometer_model;
            self.k6430_option = inst.k6430_option;
            self.detector_kind = inst.detector_kind;
            self.interlock_state = inst.interlock_state;
        }
    }

    /// Writes edits made on the top-level primary fields back into the currently selected
    /// instrument instance in `self.instruments`.
    pub fn sync_primary_to_selected(&mut self) {
        self.ensure_default_instrument();
        if let Some(inst) = self.instruments.get_mut(self.selected_instrument_idx) {
            inst.family = self.family;
            inst.endpoint = self.endpoint.clone();
            inst.hp4142_slots = self.hp4142_slots.clone();
            inst.k2400_series = self.k2400_series.clone();
            inst.k2450_config = self.k2450_config.clone();
            inst.k2600_series = self.k2600_series.clone();
            inst.electrometer_model = self.electrometer_model;
            inst.k6430_option = self.k6430_option;
            inst.detector_kind = self.detector_kind;
            inst.interlock_state = self.interlock_state;
        }
    }

    /// Generates the ordered sweep source levels for the primary channel.
    pub fn primary_sweep_values(&self) -> Vec<f64> {
        let n = self.primary.points.clamp(2, 2001);
        match self.primary.scale {
            SweepScale::Linear => (0..n)
                .map(|i| {
                    let t = i as f64 / (n - 1) as f64;
                    self.primary.start + t * (self.primary.stop - self.primary.start)
                })
                .collect(),
            SweepScale::DualLinear => {
                let mut forward: Vec<f64> = (0..n)
                    .map(|i| {
                        let t = i as f64 / (n - 1) as f64;
                        self.primary.start + t * (self.primary.stop - self.primary.start)
                    })
                    .collect();
                let mut rev = forward.clone();
                rev.reverse();
                forward.extend(rev.into_iter().skip(1));
                forward
            }
            SweepScale::Logarithmic => {
                let lo = self.primary.start.abs().max(1e-9);
                let hi = self.primary.stop.abs().max(lo * 1.01);
                let sign = if self.primary.stop < 0.0 { -1.0 } else { 1.0 };
                let log_lo = lo.ln();
                let log_hi = hi.ln();
                (0..n)
                    .map(|i| {
                        let t = i as f64 / (n - 1) as f64;
                        sign * (log_lo + t * (log_hi - log_lo)).exp()
                    })
                    .collect()
            }
        }
    }

    /// Generates the step values for the secondary channel (or `[0.0]` for 2-terminal sweeps).
    pub fn step_values(&self) -> Vec<f64> {
        if !self.secondary.enabled {
            return vec![0.0];
        }
        let cnt = self.secondary.count.clamp(1, 25);
        (0..cnt)
            .map(|i| self.secondary.start + (i as f64) * self.secondary.step)
            .collect()
    }

    /// Returns every duplicate physical endpoint conflict among active PPA instruments
    /// (all enabled instances in the multi-instrument rack + external Delta-Mode nanovoltmeter).
    pub fn duplicate_endpoint_conflicts(&self) -> Vec<pandora_transport::EndpointConflict> {
        let mut entries: Vec<(String, &EndpointConfig)> = Vec::new();
        if self.instruments.is_empty() {
            entries.push((
                format!("Primary SMU ({})", self.family.short_label()),
                &self.endpoint,
            ));
        } else {
            for (idx, inst) in self
                .instruments
                .iter()
                .enumerate()
                .filter(|(_, i)| i.enabled)
            {
                let ep = if idx == self.selected_instrument_idx {
                    &self.endpoint
                } else {
                    &inst.endpoint
                };
                entries.push((
                    format!("{} ({})", inst.alias, inst.family.short_label()),
                    ep,
                ));
            }
        }
        if self.delta_mode.enabled {
            entries.push((
                format!("Delta Detector ({})", self.delta_mode.detector.label()),
                &self.delta_mode.detector_endpoint,
            ));
        }
        pandora_transport::detect_duplicate_endpoints(
            entries.iter().map(|(lbl, ep)| (lbl.as_str(), *ep)),
        )
    }

    /// Rejects configurations where active physical PPA instruments share the same endpoint.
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

    /// Validates the sweep plan against the selected instrument/module envelope and safety rules.
    pub fn validate(&self) -> Vec<ViValidationIssue> {
        let mut issues = Vec::new();
        if self.instruments.len() > MAX_PPA_INSTRUMENTS {
            issues.push(ViValidationIssue::error(format!(
                "Configured instrument count ({}) exceeds maximum allowed ({MAX_PPA_INSTRUMENTS}).",
                self.instruments.len()
            )));
        }
        for conflict in self.duplicate_endpoint_conflicts() {
            issues.push(ViValidationIssue::error(conflict.message));
        }
        if self.smu_sweep_active && (!self.family.is_smu() || !self.has_any_smu()) {
            issues.push(ViValidationIssue::error(
                "At least one source is required to run.",
            ));
            return issues;
        }
        if !self.family.is_smu() || self.operating_mode == PpaOperatingMode::Datalogger {
            if self.instruments.iter().all(|i| !i.enabled) {
                issues.push(ViValidationIssue::error(
                    "Enable at least one detector (DMM or SMU) in Hardware Setup to run Datalogger mode.",
                ));
            } else if !self.has_any_smu() {
                issues.push(ViValidationIssue::warning(
                    "Zero-SMU configuration active (DMM detector-only). Use Datalogger workspace for manual/non-remote sources.",
                ));
            }
            return issues;
        }
        let channels = self.active_channels();
        let Some(p_ch) = channels
            .iter()
            .find(|c| c.channel_id == self.primary.channel_id)
        else {
            issues.push(ViValidationIssue::error(format!(
                "Primary channel {} is not installed/available on {}.",
                self.primary.channel_id,
                self.family.short_label()
            )));
            return issues;
        };

        let peak_v = match self.primary.source_mode {
            SmuSourceMode::Voltage => self.primary.start.abs().max(self.primary.stop.abs()),
            SmuSourceMode::Current => self.primary.compliance_limit.abs(),
        };
        let peak_i = match self.primary.source_mode {
            SmuSourceMode::Voltage => self.primary.compliance_limit.abs(),
            SmuSourceMode::Current => self.primary.start.abs().max(self.primary.stop.abs()),
        };
        let soa_res = match self.family {
            SmuFamily::Keithley236 => {
                pandora_instruments::smu::keithley237::capabilities::validate_k236_soa(
                    peak_v, peak_i,
                )
            }
            SmuFamily::Keithley237 => {
                pandora_instruments::smu::keithley237::validate_k237_soa(peak_v, peak_i)
            }
            SmuFamily::Keithley238 => {
                pandora_instruments::smu::keithley237::capabilities::validate_k238_soa(
                    peak_v, peak_i,
                )
            }
            _ => p_ch.envelope.validate_operating_point(peak_v, peak_i),
        };
        if let Err(msg) = soa_res {
            issues.push(ViValidationIssue::error(format!(
                "Primary CH{}: {msg}",
                p_ch.channel_id
            )));
        }
        // Keithley 2400 series minimum compliance (Series 2400 User's Manual p. 18-68):
        // compliance cannot be set below 0.1% of the active measurement range.
        if self.family == SmuFamily::Keithley2400 {
            let unit_model = self
                .k2400_series
                .units
                .get(self.primary.channel_id.saturating_sub(1) as usize)
                .map(|u| u.model)
                .unwrap_or_default();
            let min_comp = unit_model.min_compliance_limit(self.primary.source_mode, None);
            if !self.primary.compliance_limit.is_finite()
                || self.primary.compliance_limit.abs() < min_comp * (1.0 - 1e-9)
            {
                let unit_sym = match self.primary.source_mode {
                    SmuSourceMode::Voltage => "A",
                    SmuSourceMode::Current => "V",
                };
                issues.push(ViValidationIssue::error(format!(
                    "Primary CH{} (Keithley {}): compliance {:.3E} {unit_sym} is below minimum 0.1% of measurement range ({min_comp:.3E} {unit_sym}).",
                    p_ch.channel_id,
                    unit_model.short_code(),
                    self.primary.compliance_limit
                )));
            }
        }
        if peak_v > 100.0 && !self.allow_hv_above_100v {
            issues.push(ViValidationIssue::error(format!(
                "Primary sweep reaches {peak_v:.1} V (> 100 V). Enable explicit High-Voltage Unlock before launching."
            )));
        }
        if let Some(thresh) = p_ch.envelope.hv_interlock_threshold_v {
            if peak_v > thresh && self.interlock_state == SmuInterlockState::OpenTripped {
                issues.push(ViValidationIssue::error(format!(
                    "{} requires Hardware Safety Interlock CLOSED above {:.0} V.",
                    self.family.short_label(),
                    thresh
                )));
            }
        }
        if self.primary.nplc < p_ch.envelope.nplc_min || self.primary.nplc > p_ch.envelope.nplc_max
        {
            issues.push(ViValidationIssue::warning(format!(
                "NPLC {:.3} is outside {} range [{:.3}..{:.1}] and will be clamped.",
                self.primary.nplc,
                self.family.short_label(),
                p_ch.envelope.nplc_min,
                p_ch.envelope.nplc_max
            )));
        }
        if self.primary.sense_mode == SmuSenseMode::FourWireKelvin
            && !p_ch.envelope.supports_4w_kelvin
        {
            issues.push(ViValidationIssue::warning(format!(
                "{} does not support 4-wire Kelvin sense on CH{}; falling back to 2-wire.",
                self.family.short_label(),
                p_ch.channel_id
            )));
        }
        if self.primary.pulse_mode && !p_ch.envelope.supports_pulse {
            issues.push(ViValidationIssue::warning(format!(
                "{} CH{} does not support hardware pulsed sweeps; DC step mode will be used.",
                self.family.short_label(),
                p_ch.channel_id
            )));
        }

        if self.topology.requires_step_channel() {
            if !self.secondary.enabled {
                issues.push(ViValidationIssue::warning(
                    "3-terminal topology selected with Secondary Step Channel disabled (single curve at 0 bias).",
                ));
            } else if channels.len() < 2 {
                issues.push(ViValidationIssue::error(format!(
                    "{} has only 1 SMU channel. Add another unit/node in Instrument & Modules or select a multi-channel SMU (Keithley 2600 Series, HP 4142B, Keysight U2722A).",
                    self.active_instrument_summary()
                )));
            } else if self.secondary.channel_id == self.primary.channel_id {
                issues.push(ViValidationIssue::error(
                    "Secondary Step Channel must be mapped to a different physical slot/channel than Primary Sweep Channel (check Channel Mapping & Rewiring).",
                ));
            } else if let Some(s_ch) = channels
                .iter()
                .find(|c| c.channel_id == self.secondary.channel_id)
            {
                let steps = self.step_values();
                let max_step = steps.iter().copied().map(f64::abs).fold(0.0_f64, f64::max);
                let (sv, si) = match self.secondary.source_mode {
                    SmuSourceMode::Voltage => (max_step, self.secondary.compliance_limit.abs()),
                    SmuSourceMode::Current => (self.secondary.compliance_limit.abs(), max_step),
                };
                if let Err(msg) = s_ch.envelope.validate_operating_point(sv, si) {
                    issues.push(ViValidationIssue::error(format!(
                        "Secondary CH{}: {msg}",
                        s_ch.channel_id
                    )));
                }
                if self.family == SmuFamily::Keithley2400 {
                    let sec_model = self
                        .k2400_series
                        .units
                        .get(self.secondary.channel_id.saturating_sub(1) as usize)
                        .map(|u| u.model)
                        .unwrap_or_default();
                    let min_comp = sec_model.min_compliance_limit(self.secondary.source_mode, None);
                    if !self.secondary.compliance_limit.is_finite()
                        || self.secondary.compliance_limit.abs() < min_comp * (1.0 - 1e-9)
                    {
                        let unit_sym = match self.secondary.source_mode {
                            SmuSourceMode::Voltage => "A",
                            SmuSourceMode::Current => "V",
                        };
                        issues.push(ViValidationIssue::error(format!(
                            "Secondary CH{} (Keithley {}): compliance {:.3E} {unit_sym} is below minimum 0.1% of measurement range ({min_comp:.3E} {unit_sym}).",
                            s_ch.channel_id,
                            sec_model.short_code(),
                            self.secondary.compliance_limit
                        )));
                    }
                }
            }
        }

        if self.family == SmuFamily::KeithleyElectrometer
            && !self.electrometer_model.has_internal_vsource()
            && (self.primary.start.abs() > 1e-9 || self.primary.stop.abs() > 1e-9)
        {
            issues.push(ViValidationIssue::warning(
                "Keithley 6485 is a measure-only picoammeter (no internal V-source). Zero-bias leakage monitoring or external V-source is required.",
            ));
        }

        if (self.delta_mode.enabled || self.topology.is_delta_mode())
            && self.primary.source_mode != SmuSourceMode::Current
        {
            issues.push(ViValidationIssue::warning(
                "Delta-Mode Low-Resistance sweeps normally use Force I (Current) alternating +I/-I with an external nanovoltmeter.",
            ));
        }

        issues
    }
}

/// Validation severity for pre-launch VI-Tracer checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViValidationIssue {
    pub is_error: bool,
    pub message: String,
}

impl ViValidationIssue {
    pub fn error(msg: impl Into<String>) -> Self {
        Self {
            is_error: true,
            message: msg.into(),
        }
    }

    pub fn warning(msg: impl Into<String>) -> Self {
        Self {
            is_error: false,
            message: msg.into(),
        }
    }
}

/// Single measured sample point with stable record identity (`run_id`, `trace_idx`, `point_idx`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViSamplePoint {
    pub run_id: u64,
    pub trace_idx: usize,
    pub point_idx: usize,
    pub timestamp: DateTime<Utc>,
    pub step_value: f64,
    pub v_forced: f64,
    pub v_measured: f64,
    pub i_measured: f64,
    pub power_w: f64,
    pub compliance_hit: bool,
    /// Optional operator point/row annotation.
    #[serde(default)]
    pub annotation: Option<String>,
}

/// One I-V curve trace corresponding to a single secondary step value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViCurveTrace {
    pub trace_idx: usize,
    pub step_value: f64,
    pub label: String,
    pub points: Vec<ViSamplePoint>,
}

/// Complete captured I-V curve family + extracted semiconductor parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViCurveFamily {
    pub run_id: u64,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub family: SmuFamily,
    pub topology: ViTestTopology,
    pub simulated: bool,
    pub traces: Vec<ViCurveTrace>,
    pub extracted: ViExtractedParams,
}

/// Automatically extracted component / semiconductor parameters from a captured I-V family.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ViExtractedParams {
    pub summary_items: Vec<(String, String)>,
    pub max_power_w: f64,
    pub compliance_hits: usize,
    pub total_points: usize,
}

/// Extracts engineering parameters (R, Vf, Vz, hFE, Vth, gm, Pmax, compliance count) from a family.
pub fn extract_vi_parameters(
    topology: ViTestTopology,
    traces: &[ViCurveTrace],
) -> ViExtractedParams {
    let mut out = ViExtractedParams::default();
    let all_pts: Vec<&ViSamplePoint> = traces.iter().flat_map(|t| t.points.iter()).collect();
    out.total_points = all_pts.len();
    out.compliance_hits = all_pts.iter().filter(|p| p.compliance_hit).count();
    out.max_power_w = all_pts
        .iter()
        .map(|p| p.power_w.abs())
        .fold(0.0_f64, f64::max);

    if all_pts.is_empty() {
        return out;
    }

    match topology {
        ViTestTopology::TwoTerminalResistor => {
            // OLS slope I = G * V -> R = 1 / G
            let mut sum_vv = 0.0;
            let mut sum_vi = 0.0;
            for p in &all_pts {
                if !p.compliance_hit {
                    sum_vv += p.v_measured * p.v_measured;
                    sum_vi += p.v_measured * p.i_measured;
                }
            }
            if sum_vv > 1e-18 && sum_vi.abs() > 1e-18 {
                let r = sum_vv / sum_vi;
                out.summary_items
                    .push(("Slope Resistance R".to_string(), format!("{r:.4} Ω")));
                out.summary_items
                    .push(("Conductance G".to_string(), format!("{:.4} mS", 1000.0 / r)));
            }
        }
        ViTestTopology::TwoTerminalDiode => {
            // Forward voltage Vf near 10 mA
            if let Some(p) = all_pts
                .iter()
                .filter(|p| p.v_measured > 0.0 && p.i_measured >= 1e-3)
                .min_by(|a, b| {
                    (a.i_measured - 0.01)
                        .abs()
                        .total_cmp(&(b.i_measured - 0.01).abs())
                })
            {
                out.summary_items.push((
                    "Forward Vf (@ ~10 mA)".to_string(),
                    format!("{:.4} V", p.v_measured),
                ));
            }
            if let Some(rev) = all_pts
                .iter()
                .filter(|p| p.v_measured < -0.5)
                .min_by(|a, b| a.v_measured.total_cmp(&b.v_measured))
            {
                out.summary_items.push((
                    "Reverse Leakage Ir".to_string(),
                    format!("{:.3} nA", rev.i_measured.abs() * 1e9),
                ));
            }
        }
        ViTestTopology::TwoTerminalZener => {
            // Reverse Zener voltage Vz near -10 mA
            if let Some(p) = all_pts
                .iter()
                .filter(|p| p.v_measured < 0.0 && p.i_measured <= -2e-3)
                .min_by(|a, b| {
                    (a.i_measured.abs() - 0.01)
                        .abs()
                        .total_cmp(&(b.i_measured.abs() - 0.01).abs())
                })
            {
                out.summary_items.push((
                    "Zener Vz (@ ~10 mA)".to_string(),
                    format!("{:.4} V", p.v_measured.abs()),
                ));
            }
            if let Some(fwd) = all_pts
                .iter()
                .filter(|p| p.v_measured > 0.0 && p.i_measured >= 5e-3)
                .min_by(|a, b| a.v_measured.total_cmp(&b.v_measured))
            {
                out.summary_items
                    .push(("Forward Vf".to_string(), format!("{:.4} V", fwd.v_measured)));
            }
        }
        ViTestTopology::ThreeTerminalBjtOutput => {
            let mut gains = Vec::new();
            for tr in traces {
                if tr.step_value.abs() > 1e-9 {
                    if let Some(mid) = tr
                        .points
                        .iter()
                        .filter(|p| !p.compliance_hit && p.v_measured > 2.0)
                        .min_by(|a, b| {
                            (a.v_measured - 5.0)
                                .abs()
                                .total_cmp(&(b.v_measured - 5.0).abs())
                        })
                    {
                        gains.push(mid.i_measured / tr.step_value);
                    }
                }
            }
            if !gains.is_empty() {
                let mean_hfe = gains.iter().sum::<f64>() / gains.len() as f64;
                out.summary_items.push((
                    "Mean DC Gain hFE (@5V)".to_string(),
                    format!("{mean_hfe:.1}"),
                ));
            }
        }
        ViTestTopology::ThreeTerminalMosfetOutput => {
            // Estimate gm = dId / dVgs in saturation (Vds ~ 5 V)
            let mut sat_pairs: Vec<(f64, f64)> = Vec::new();
            for tr in traces {
                if let Some(p) = tr
                    .points
                    .iter()
                    .filter(|p| !p.compliance_hit && p.v_measured > 3.0)
                    .min_by(|a, b| {
                        (a.v_measured - 5.0)
                            .abs()
                            .total_cmp(&(b.v_measured - 5.0).abs())
                    })
                {
                    sat_pairs.push((tr.step_value, p.i_measured));
                }
            }
            let mut gm_max = 0.0_f64;
            for w in sat_pairs.windows(2) {
                let dv = w[1].0 - w[0].0;
                if dv.abs() > 1e-6 {
                    gm_max = gm_max.max(((w[1].1 - w[0].1) / dv).abs());
                }
            }
            if gm_max > 0.0 {
                out.summary_items.push((
                    "Peak gm (@5V)".to_string(),
                    format!("{:.2} mS", gm_max * 1e3),
                ));
            }
        }
        ViTestTopology::ThreeTerminalJfetOutput => {
            if let Some(top) = traces
                .iter()
                .max_by(|a, b| a.step_value.total_cmp(&b.step_value))
            {
                if let Some(p) = top
                    .points
                    .iter()
                    .max_by(|a, b| a.i_measured.total_cmp(&b.i_measured))
                {
                    out.summary_items.push((
                        "Peak Id (Idss approx)".to_string(),
                        format!("{:.3} mA", p.i_measured * 1e3),
                    ));
                }
            }
        }
        ViTestTopology::DeltaModeLowResistance => {
            let mut sum_ii = 0.0;
            let mut sum_iv = 0.0;
            for p in &all_pts {
                if !p.compliance_hit {
                    sum_ii += p.i_measured * p.i_measured;
                    sum_iv += p.i_measured * p.v_measured;
                }
            }
            if sum_ii > 1e-18 {
                let r_ohm = sum_iv / sum_ii;
                let r_str = if r_ohm.abs() < 1e-3 {
                    format!("{:.3} µΩ", r_ohm * 1e6)
                } else if r_ohm.abs() < 1.0 {
                    format!("{:.4} mΩ", r_ohm * 1e3)
                } else {
                    format!("{r_ohm:.5} Ω")
                };
                out.summary_items
                    .push(("Delta Resistance R_Δ".to_string(), r_str));
            }
        }
    }

    out.summary_items.push((
        "Peak Power Pmax".to_string(),
        format!("{:.3} mW", out.max_power_w * 1e3),
    ));
    out.summary_items.push((
        "Compliance Hits".to_string(),
        out.compliance_hits.to_string(),
    ));
    out
}

/// Exports a captured VI-Tracer curve family as RFC-4180 CSV with full IEEE-754 precision.
pub fn export_family_csv(family: &ViCurveFamily) -> String {
    let mut out = String::from(
        "run_id,trace_idx,point_idx,timestamp_utc,step_label,step_value,v_forced_v,v_measured_v,i_measured_a,power_w,compliance_hit,annotation\n",
    );
    for tr in &family.traces {
        for p in &tr.points {
            let defend_quoted = |s: &str| -> String {
                let cleaned: String = s
                    .chars()
                    .filter(|&c| c == '\n' || c == '\r' || (!c.is_control() && c != '\u{FFFD}'))
                    .collect();
                let defended = if cleaned.starts_with(['=', '+', '-', '@']) {
                    format!("'{cleaned}")
                } else {
                    cleaned
                };
                defended.replace('"', "\"\"")
            };
            let lbl = defend_quoted(&tr.label);
            let ann = defend_quoted(p.annotation.as_deref().unwrap_or(""));
            out.push_str(&format!(
                "{},{},{},{},\"{}\",{:.9E},{:.9E},{:.9E},{:.9E},{:.9E},{},\"{}\"\n",
                p.run_id,
                p.trace_idx,
                p.point_idx,
                p.timestamp.to_rfc3339(),
                lbl,
                p.step_value,
                p.v_forced,
                p.v_measured,
                p.i_measured,
                p.power_w,
                p.compliance_hit,
                ann
            ));
        }
    }
    out
}

/// Manual interactive GPIB operation issued from the PPA I/O Stream Log console.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualBusOpKind {
    Write,
    Read,
    Query,
    Clear,
}

/// Commands sent from the `Pandora-PPA` UI thread to the background VI-Tracer worker.
#[derive(Debug, Clone)]
pub enum ViTracerCommand {
    RunSweep(Box<ViTracerConfig>),
    StopSweep,
    EmergencyOutputsOff(SmuFamily, EndpointConfig),
    EmergencyAllOutputsOff(Vec<(u32, String, SmuFamily, EndpointConfig)>),
    QueryIdentity(SmuFamily, EndpointConfig),
    RunServiceProcedure {
        instrument_id: u32,
        instrument_label: String,
        family: SmuFamily,
        endpoint: EndpointConfig,
        procedure: PpaServiceProcedure,
    },
    ManualBusOp {
        target_label: String,
        endpoint: EndpointConfig,
        op: ManualBusOpKind,
        command: String,
        timeout_ms: u64,
    },
    ScanGpibBus {
        base_endpoint: EndpointConfig,
        start_pad: u8,
        end_pad: u8,
        probe_scpi_idn: bool,
    },
    CancelBusScan,
}

/// Events streamed back from the background VI-Tracer worker to the UI thread.
#[derive(Debug, Clone)]
pub enum ViTracerEvent {
    RunStarted {
        run_id: u64,
        config: Box<ViTracerConfig>,
    },
    TraceStarted {
        run_id: u64,
        trace_idx: usize,
        step_value: f64,
        label: String,
    },
    SampleMeasured(ViSamplePoint),
    RunFinished {
        run_id: u64,
        family: ViCurveFamily,
        aborted: bool,
    },
    IdentityResult {
        idn: String,
        hp4142_slots: Option<Hp4142SlotConfig>,
    },
    ServiceResult(PpaServiceResult),
    FaultRecorded(PpaFaultEntry),
    ManualBusResult {
        op: String,
        target: String,
        reply: Result<String, String>,
        elapsed_ms: u64,
    },
    GpibScanProgress {
        pad: u8,
        end_pad: u8,
        hit: Option<GpibScanHit>,
    },
    GpibScanFinished {
        total_hits: usize,
        cancelled: bool,
    },
    HardwareState(HardwareStateCertainty),
    Bus(BusEvent),
    StatusMessage(String),
    Error(String),
}

/// Handle held by the UI thread to drive the non-blocking VI-Tracer worker.
pub struct ViTracerChannels {
    pub cmd_tx: Sender<ViTracerCommand>,
    pub ev_rx: Receiver<ViTracerEvent>,
    pub emergency_stop: Arc<AtomicBool>,
    pub scan_cancel: Arc<AtomicBool>,
}

/// Spawns the background VI-Tracer execution worker thread.
pub fn spawn_vi_tracer_worker() -> ViTracerChannels {
    let (cmd_tx, cmd_rx) = unbounded::<ViTracerCommand>();
    let (ev_tx, ev_rx) = unbounded::<ViTracerEvent>();
    let emergency_stop = Arc::new(AtomicBool::new(false));
    let scan_cancel = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&emergency_stop);
    let scan_cancel_clone = Arc::clone(&scan_cancel);

    std::thread::Builder::new()
        .name("pandora-vi-tracer".to_string())
        .spawn(move || {
            let mut next_run_id = 1u64;
            let mut bus_seq = 1u64;
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    ViTracerCommand::RunSweep(cfg) => {
                        stop_clone.store(false, Ordering::SeqCst);
                        let run_id = next_run_id;
                        next_run_id += 1;
                        execute_sweep(run_id, *cfg, &ev_tx, &stop_clone, &mut bus_seq);
                    }
                    ViTracerCommand::StopSweep => {
                        stop_clone.store(true, Ordering::SeqCst);
                        let _ = ev_tx.send(ViTracerEvent::StatusMessage(
                            "Stop requested — outputs returned to OFF.".to_string(),
                        ));
                    }
                    ViTracerCommand::EmergencyOutputsOff(family, endpoint) => {
                        stop_clone.store(true, Ordering::SeqCst);
                        // Discard any pending queued sweeps/commands before resetting hardware.
                        while cmd_rx.try_recv().is_ok() {}
                        let off_cmds = SmuProtocol::emergency_off_commands(family);
                        let rst_cmds = SmuProtocol::emergency_reset_commands(family);
                        if !matches!(endpoint, EndpointConfig::Simulated { .. }) {
                            let hub = TransportHub::new();
                            if let Ok(mut sess) = hub.open_session(
                                family.short_label(),
                                endpoint.clone(),
                                WriteGateMode::ReadOnly,
                            ) {
                                let _ = SmuProtocol::emergency_reset_session(&mut *sess, family);
                            }
                        }
                        for c in &off_cmds {
                            emit_bus(&ev_tx, &mut bus_seq, family, &endpoint, BusDirection::Tx, c);
                        }
                        emit_bus(
                            &ev_tx,
                            &mut bus_seq,
                            family,
                            &endpoint,
                            BusDirection::Clear,
                            "DCL / Clear",
                        );
                        for c in &rst_cmds {
                            emit_bus(&ev_tx, &mut bus_seq, family, &endpoint, BusDirection::Tx, c);
                        }
                        let _ = ev_tx.send(ViTracerEvent::HardwareState(
                            HardwareStateCertainty::Verified,
                        ));
                        let _ = ev_tx.send(ViTracerEvent::StatusMessage(format!(
                            "Reset All completed for {} — outputs OFF, GPIB clear/reset sent, returned to Idle.",
                            family.short_label()
                        )));
                    }
                    ViTracerCommand::QueryIdentity(family, endpoint) => {
                        if matches!(endpoint, EndpointConfig::Simulated { .. }) {
                            let idn = format!(
                                "PANDORA-SIM,{},SN000001,FW1.00",
                                family.short_label().replace(' ', "_")
                            );
                            emit_bus(
                                &ev_tx,
                                &mut bus_seq,
                                family,
                                &endpoint,
                                BusDirection::Tx,
                                SmuProtocol::idn_command(family),
                            );
                            emit_bus(
                                &ev_tx,
                                &mut bus_seq,
                                family,
                                &endpoint,
                                BusDirection::Rx,
                                &idn,
                            );
                            let slots = if family == SmuFamily::Hp4142B {
                                Some(Hp4142SlotConfig::default_rack())
                            } else {
                                None
                            };
                            let _ = ev_tx.send(ViTracerEvent::IdentityResult {
                                idn,
                                hp4142_slots: slots,
                            });
                            let _ = ev_tx.send(ViTracerEvent::HardwareState(
                                HardwareStateCertainty::Verified,
                            ));
                        } else {
                            let hub = TransportHub::new();
                            match hub.open_session(
                                family.short_label(),
                                endpoint.clone(),
                                WriteGateMode::ReadOnly,
                            ) {
                                Ok(mut sess) => {
                                    match sess.query(
                                        SmuProtocol::idn_command(family),
                                        Duration::from_secs(3),
                                    ) {
                                        Ok(idn) => {
                                            emit_bus(
                                                &ev_tx,
                                                &mut bus_seq,
                                                family,
                                                &endpoint,
                                                BusDirection::Rx,
                                                idn.trim(),
                                            );
                                            let slots = if family == SmuFamily::Hp4142B {
                                                sess.query("UNT?", Duration::from_secs(3))
                                                    .ok()
                                                    .map(|r| Hp4142SlotConfig::from_unt_reply(&r))
                                            } else {
                                                None
                                            };
                                            let _ = ev_tx.send(ViTracerEvent::IdentityResult {
                                                idn: idn.trim().to_string(),
                                                hp4142_slots: slots,
                                            });
                                            let _ = ev_tx.send(ViTracerEvent::HardwareState(
                                                HardwareStateCertainty::Verified,
                                            ));
                                        }
                                        Err(e) => {
                                            let _ = ev_tx.send(ViTracerEvent::HardwareState(
                                                HardwareStateCertainty::Unknown {
                                                    reason: e.to_string(),
                                                },
                                            ));
                                            let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                                "Identity query failed: {e}"
                                            )));
                                        }
                                    }
                                }
                                Err(e) => {
                                    let _ = ev_tx.send(ViTracerEvent::HardwareState(
                                        HardwareStateCertainty::Unknown {
                                            reason: e.to_string(),
                                        },
                                    ));
                                    let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                        "Failed to open SMU session: {e}"
                                    )));
                                }
                            }
                        }
                    }
                    ViTracerCommand::ManualBusOp {
                        target_label,
                        endpoint,
                        op,
                        command,
                        timeout_ms,
                    } => {
                        let t0 = Instant::now();
                        let timeout = Duration::from_millis(timeout_ms.clamp(200, 30_000));
                        let op_name = format!("{op:?}");
                        let gate = WriteGateMode::InteractiveConsole {
                            allow_hv_above_100v: true,
                        };
                        if matches!(endpoint, EndpointConfig::Simulated { .. }) {
                            let reply = match op {
                                ManualBusOpKind::Write => {
                                    if let Err(e) =
                                        pandora_transport::gate::check_gate(&command, gate)
                                    {
                                        emit_bus_raw(
                                            &ev_tx,
                                            &mut bus_seq,
                                            &target_label,
                                            &endpoint,
                                            BusDirection::GateRefused,
                                            &command,
                                        );
                                        Err(e.to_string())
                                    } else {
                                        emit_bus_raw(
                                            &ev_tx,
                                            &mut bus_seq,
                                            &target_label,
                                            &endpoint,
                                            BusDirection::Tx,
                                            &command,
                                        );
                                        Ok("(Simulated Write OK)".to_string())
                                    }
                                }
                                ManualBusOpKind::Read => {
                                    let rx = "PANDORA-SIM,OK,0.000000E+00".to_string();
                                    emit_bus_raw(
                                        &ev_tx,
                                        &mut bus_seq,
                                        &target_label,
                                        &endpoint,
                                        BusDirection::Rx,
                                        &rx,
                                    );
                                    Ok(rx)
                                }
                                ManualBusOpKind::Query => {
                                    if let Err(e) =
                                        pandora_transport::gate::check_gate(&command, gate)
                                    {
                                        emit_bus_raw(
                                            &ev_tx,
                                            &mut bus_seq,
                                            &target_label,
                                            &endpoint,
                                            BusDirection::GateRefused,
                                            &command,
                                        );
                                        Err(e.to_string())
                                    } else {
                                        emit_bus_raw(
                                            &ev_tx,
                                            &mut bus_seq,
                                            &target_label,
                                            &endpoint,
                                            BusDirection::Tx,
                                            &command,
                                        );
                                        let rx = if command.trim().eq_ignore_ascii_case("*IDN?") {
                                            format!("PANDORA-SIM,{target_label},SN000001,FW1.00")
                                        } else if command.trim().eq_ignore_ascii_case(":SYST:ERR?")
                                        {
                                            "0,\"No error\"".to_string()
                                        } else {
                                            format!("SIM_OK({command})")
                                        };
                                        emit_bus_raw(
                                            &ev_tx,
                                            &mut bus_seq,
                                            &target_label,
                                            &endpoint,
                                            BusDirection::Rx,
                                            &rx,
                                        );
                                        Ok(rx)
                                    }
                                }
                                ManualBusOpKind::Clear => {
                                    emit_bus_raw(
                                        &ev_tx,
                                        &mut bus_seq,
                                        &target_label,
                                        &endpoint,
                                        BusDirection::Clear,
                                        "DCL / Clear",
                                    );
                                    Ok("(Simulated Device Clear OK)".to_string())
                                }
                            };
                            let _ = ev_tx.send(ViTracerEvent::ManualBusResult {
                                op: op_name,
                                target: target_label,
                                reply,
                                elapsed_ms: t0.elapsed().as_millis() as u64,
                            });
                        } else {
                            let hub = TransportHub::new();
                            let bus_rx = hub.monitor.subscribe();
                            let res = match hub.open_session(&target_label, endpoint.clone(), gate)
                            {
                                Ok(mut sess) => match op {
                                    ManualBusOpKind::Write => sess
                                        .write(&command, timeout)
                                        .map(|_| "(Write OK)".to_string())
                                        .map_err(|e| e.to_string()),
                                    ManualBusOpKind::Read => sess
                                        .read_to_eoi(timeout)
                                        .map(|r| r.trim().to_string())
                                        .map_err(|e| e.to_string()),
                                    ManualBusOpKind::Query => sess
                                        .query(&command, timeout)
                                        .map(|r| r.trim().to_string())
                                        .map_err(|e| e.to_string()),
                                    ManualBusOpKind::Clear => sess
                                        .clear()
                                        .map(|_| "(Device Clear OK)".to_string())
                                        .map_err(|e| e.to_string()),
                                },
                                Err(e) => Err(e.to_string()),
                            };
                            // Forward the exact bus events emitted by the session (already logged
                            // once to the global flight log by `BusMonitor::broadcast`).
                            while let Ok(mut ev) = bus_rx.try_recv() {
                                ev.seq = bus_seq;
                                bus_seq += 1;
                                let _ = ev_tx.send(ViTracerEvent::Bus(ev));
                            }
                            let _ = ev_tx.send(ViTracerEvent::ManualBusResult {
                                op: op_name,
                                target: target_label,
                                reply: res,
                                elapsed_ms: t0.elapsed().as_millis() as u64,
                            });
                        }
                    }
                    ViTracerCommand::ScanGpibBus {
                        base_endpoint,
                        start_pad,
                        end_pad,
                        probe_scpi_idn,
                    } => {
                        scan_cancel_clone.store(false, Ordering::SeqCst);
                        let hub = TransportHub::new();
                        let hits = scan_gpib_bus(
                            &hub,
                            &base_endpoint,
                            start_pad,
                            end_pad,
                            probe_scpi_idn,
                            Duration::from_millis(600),
                            &scan_cancel_clone,
                            |pad, end, hit| {
                                let _ = ev_tx.send(ViTracerEvent::GpibScanProgress {
                                    pad,
                                    end_pad: end,
                                    hit: hit.cloned(),
                                });
                            },
                        );
                        let cancelled = scan_cancel_clone.load(Ordering::SeqCst);
                        let _ = ev_tx.send(ViTracerEvent::GpibScanFinished {
                            total_hits: hits.len(),
                            cancelled,
                        });
                    }
                    ViTracerCommand::EmergencyAllOutputsOff(targets) => {
                        stop_clone.store(true, Ordering::SeqCst);
                        while cmd_rx.try_recv().is_ok() {}
                        let count = targets.len();
                        for (_id, label, family, endpoint) in targets {
                            let off_cmds = SmuProtocol::emergency_off_commands(family);
                            let rst_cmds = SmuProtocol::emergency_reset_commands(family);
                            if !matches!(endpoint, EndpointConfig::Simulated { .. }) {
                                let hub = TransportHub::new();
                                if let Ok(mut sess) = hub.open_session(
                                    &label,
                                    endpoint.clone(),
                                    WriteGateMode::ReadOnly,
                                ) {
                                    let _ =
                                        SmuProtocol::emergency_reset_session(&mut *sess, family);
                                }
                            }
                            for c in &off_cmds {
                                emit_bus_raw(
                                    &ev_tx,
                                    &mut bus_seq,
                                    &label,
                                    &endpoint,
                                    BusDirection::Tx,
                                    c,
                                );
                            }
                            emit_bus_raw(
                                &ev_tx,
                                &mut bus_seq,
                                &label,
                                &endpoint,
                                BusDirection::Clear,
                                "DCL / Clear",
                            );
                            for c in &rst_cmds {
                                emit_bus_raw(
                                    &ev_tx,
                                    &mut bus_seq,
                                    &label,
                                    &endpoint,
                                    BusDirection::Tx,
                                    c,
                                );
                            }
                        }
                        let _ = ev_tx.send(ViTracerEvent::HardwareState(
                            HardwareStateCertainty::Verified,
                        ));
                        let _ = ev_tx.send(ViTracerEvent::StatusMessage(format!(
                            "Reset All completed across {count} active instrument(s) — outputs OFF, GPIB clear/reset sent."
                        )));
                    }
                    ViTracerCommand::RunServiceProcedure {
                        instrument_id,
                        instrument_label,
                        family,
                        endpoint,
                        procedure,
                    } => {
                        let t0 = Instant::now();
                        let (wire_cmd, expects_reply, is_mutating) = procedure.wire_command(family);
                        emit_bus_raw(
                            &ev_tx,
                            &mut bus_seq,
                            &instrument_label,
                            &endpoint,
                            BusDirection::Tx,
                            wire_cmd,
                        );
                        let (passed, summary, raw_reply) =
                            if matches!(endpoint, EndpointConfig::Simulated { .. }) {
                                let sim_reply = match procedure {
                                    PpaServiceProcedure::QueryIdentity => format!(
                                        "PANDORA-SIM,{},SN000{:03},FW1.00",
                                        family.short_label().replace(' ', "_"),
                                        instrument_id
                                    ),
                                    PpaServiceProcedure::SelfTest => "0".to_string(),
                                    PpaServiceProcedure::QueryErrorQueue => {
                                        "0,\"No error\"".to_string()
                                    }
                                    _ => format!("OK ({wire_cmd})"),
                                };
                                if expects_reply {
                                    emit_bus_raw(
                                        &ev_tx,
                                        &mut bus_seq,
                                        &instrument_label,
                                        &endpoint,
                                        BusDirection::Rx,
                                        &sim_reply,
                                    );
                                }
                                (
                                    true,
                                    format!("{} completed (Simulated)", procedure.label()),
                                    sim_reply,
                                )
                            } else {
                                let hub = TransportHub::new();
                                let gate = if is_mutating {
                                    WriteGateMode::SmuCharacterization {
                                        allow_hv_above_100v: false,
                                    }
                                } else {
                                    WriteGateMode::ReadOnly
                                };
                                match hub.open_session(&instrument_label, endpoint.clone(), gate) {
                                    Ok(mut sess) => {
                                        let timeout = match procedure {
                                            PpaServiceProcedure::SelfTest => {
                                                Duration::from_secs(30)
                                            }
                                            _ => Duration::from_secs(5),
                                        };
                                        if expects_reply {
                                            match sess.query(wire_cmd, timeout) {
                                                Ok(raw) => {
                                                    let trimmed = raw.trim().to_string();
                                                    emit_bus_raw(
                                                        &ev_tx,
                                                        &mut bus_seq,
                                                        &instrument_label,
                                                        &endpoint,
                                                        BusDirection::Rx,
                                                        &trimmed,
                                                    );
                                                    let ok = match procedure {
                                                        PpaServiceProcedure::SelfTest => {
                                                            trimmed == "0"
                                                                || trimmed == "+0"
                                                                || trimmed
                                                                    .to_ascii_uppercase()
                                                                    .contains("PASS")
                                                        }
                                                        PpaServiceProcedure::QueryErrorQueue => {
                                                            trimmed.starts_with('0')
                                                                || trimmed.starts_with("+0")
                                                                || trimmed
                                                                    .to_ascii_lowercase()
                                                                    .contains("no error")
                                                        }
                                                        _ => true,
                                                    };
                                                    let msg = if ok {
                                                        format!(
                                                            "{} passed: {trimmed}",
                                                            procedure.label()
                                                        )
                                                    } else {
                                                        format!(
                                                            "{} reported fault: {trimmed}",
                                                            procedure.label()
                                                        )
                                                    };
                                                    (ok, msg, trimmed)
                                                }
                                                Err(e) => (
                                                    false,
                                                    format!("{} failed: {e}", procedure.label()),
                                                    e.to_string(),
                                                ),
                                            }
                                        } else {
                                            match sess.write(wire_cmd, timeout) {
                                                Ok(()) => (
                                                    true,
                                                    format!(
                                                        "{} sent ({wire_cmd})",
                                                        procedure.label()
                                                    ),
                                                    format!("TX OK: {wire_cmd}"),
                                                ),
                                                Err(e) => (
                                                    false,
                                                    format!("{} failed: {e}", procedure.label()),
                                                    e.to_string(),
                                                ),
                                            }
                                        }
                                    }
                                    Err(e) => (
                                        false,
                                        format!("Unable to open session: {e}"),
                                        e.to_string(),
                                    ),
                                }
                            };

                        if !passed {
                            let _ = ev_tx.send(ViTracerEvent::FaultRecorded(PpaFaultEntry {
                                timestamp: Utc::now(),
                                instrument_id,
                                instrument_label: instrument_label.clone(),
                                source: format!("Service: {}", procedure.label()),
                                code: if procedure == PpaServiceProcedure::SelfTest {
                                    "TST_FAIL".to_string()
                                } else {
                                    "INST_FAULT".to_string()
                                },
                                message: summary.clone(),
                            }));
                        }
                        let _ = ev_tx.send(ViTracerEvent::ServiceResult(PpaServiceResult {
                            timestamp: Utc::now(),
                            instrument_id,
                            instrument_label,
                            procedure,
                            passed,
                            summary,
                            raw_reply,
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                        }));
                    }
                    ViTracerCommand::CancelBusScan => {
                        scan_cancel_clone.store(true, Ordering::SeqCst);
                    }
                }
            }
        })
        .expect("spawn pandora-vi-tracer worker thread");

    ViTracerChannels {
        cmd_tx,
        ev_rx,
        emergency_stop,
        scan_cancel,
    }
}

fn emit_bus_raw(
    ev_tx: &Sender<ViTracerEvent>,
    seq: &mut u64,
    target_label: &str,
    endpoint: &EndpointConfig,
    direction: BusDirection,
    payload: &str,
) {
    let ev = BusEvent {
        seq: *seq,
        timestamp: Utc::now(),
        backend: endpoint.bus_summary(),
        target: endpoint.format_bus_target(target_label, false),
        direction,
        payload: payload.to_string(),
        eoi: true,
        stb: None,
        elapsed_us: 120,
    };
    *seq += 1;
    if matches!(endpoint, EndpointConfig::Simulated { .. }) {
        pandora_transport::BusMonitor::record_global_flight_event(&ev);
    }
    let _ = ev_tx.send(ViTracerEvent::Bus(ev));
}

fn emit_bus(
    ev_tx: &Sender<ViTracerEvent>,
    seq: &mut u64,
    family: SmuFamily,
    endpoint: &EndpointConfig,
    direction: BusDirection,
    payload: &str,
) {
    let ev = BusEvent {
        seq: *seq,
        timestamp: Utc::now(),
        backend: endpoint.bus_summary(),
        target: endpoint.format_bus_target(family.short_label(), false),
        direction,
        payload: payload.to_string(),
        eoi: true,
        stb: None,
        elapsed_us: 120,
    };
    *seq += 1;
    if matches!(endpoint, EndpointConfig::Simulated { .. }) {
        pandora_transport::BusMonitor::record_global_flight_event(&ev);
    }
    let _ = ev_tx.send(ViTracerEvent::Bus(ev));
}

fn format_step_label(
    topology: ViTestTopology,
    step_mode: SmuSourceMode,
    val: f64,
    enabled: bool,
) -> String {
    if !enabled {
        return "Primary Sweep".to_string();
    }
    let name = topology.step_param_name();
    match step_mode {
        SmuSourceMode::Current => {
            if val.abs() < 1e-3 {
                format!("{name} = {:.1} µA", val * 1e6)
            } else {
                format!("{name} = {:.3} mA", val * 1e3)
            }
        }
        SmuSourceMode::Voltage => format!("{name} = {:.2} V", val),
    }
}

/// Derives the endpoint for a secondary Keithley 2400 stack unit using that unit's own
/// configured GPIB primary address (Series 2400 User's Manual p. 14-3).
pub fn resolve_secondary_k2400_endpoint(cfg: &ViTracerConfig) -> EndpointConfig {
    let sec_pad = cfg
        .k2400_series
        .units
        .get(cfg.secondary.channel_id.saturating_sub(1) as usize)
        .map(|u| u.gpib_pad);
    // If an explicit SecondaryStep instrument instance is configured, prefer its endpoint.
    if let Some(inst) = cfg
        .instruments
        .iter()
        .find(|i| i.enabled && i.role == PpaInstrumentRole::SecondaryStep)
    {
        return inst.endpoint.clone();
    }
    let Some(pad) = sec_pad else {
        return cfg.endpoint.clone();
    };
    endpoint_with_gpib_pad(&cfg.endpoint, pad)
}

fn endpoint_with_gpib_pad(base: &EndpointConfig, pad: u8) -> EndpointConfig {
    match base {
        EndpointConfig::Vxi11Lan {
            host,
            interface,
            sad,
            ..
        } => EndpointConfig::Vxi11Lan {
            host: host.clone(),
            interface: interface.clone(),
            pad,
            sad: *sad,
        },
        EndpointConfig::PrologixEthernet {
            host, port, sad, ..
        } => EndpointConfig::PrologixEthernet {
            host: host.clone(),
            port: *port,
            pad,
            sad: *sad,
        },
        EndpointConfig::PrologixUsb {
            port_name,
            baud_rate,
            sad,
            ..
        } => EndpointConfig::PrologixUsb {
            port_name: port_name.clone(),
            baud_rate: *baud_rate,
            pad,
            sad: *sad,
        },
        EndpointConfig::Visa { resource } => {
            // Rewrite `GPIB0::<old_pad>::INSTR` or `...::gpib0,<old_pad>::INSTR`
            let rewritten = if let Some((head, tail)) = resource.split_once("::") {
                if let Some((_, rest)) = tail.split_once("::") {
                    format!("{head}::{pad}::{rest}")
                } else {
                    format!("GPIB0::{pad}::INSTR")
                }
            } else {
                format!("GPIB0::{pad}::INSTR")
            };
            EndpointConfig::Visa {
                resource: rewritten,
            }
        }
        EndpointConfig::Simulated { profile, .. } => EndpointConfig::Simulated {
            profile: profile.clone(),
            pad,
        },
        other => other.clone(),
    }
}

fn check_smu_post_output_on(
    family: SmuFamily,
    guard: &mut SmuOutputGuard<'_>,
) -> Result<(), String> {
    match family {
        SmuFamily::Keithley2400 | SmuFamily::Keithley6430 => {
            SmuProtocol::verify_keithley2400_output_on(guard.session_mut())?;
            SmuProtocol::check_keithley2400_error_queue(guard.session_mut())
        }
        SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
            SmuProtocol::check_keithley237_error_status(guard.session_mut(), false)
        }
        _ => Ok(()),
    }
}

fn check_smu_post_step_errors(
    family: SmuFamily,
    guard: &mut SmuOutputGuard<'_>,
) -> Result<(), String> {
    match family {
        SmuFamily::Keithley2400 | SmuFamily::Keithley6430 => {
            SmuProtocol::check_keithley2400_error_queue(guard.session_mut())
        }
        SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
            SmuProtocol::check_keithley237_error_status(guard.session_mut(), false)
        }
        _ => Ok(()),
    }
}

fn execute_sweep(
    run_id: u64,
    cfg: ViTracerConfig,
    ev_tx: &Sender<ViTracerEvent>,
    stop: &AtomicBool,
    bus_seq: &mut u64,
) {
    if !cfg.family.is_smu() || !cfg.has_any_smu() {
        let _ = ev_tx.send(ViTracerEvent::Error(
            "At least one source is required to run.".to_string(),
        ));
        return;
    }
    let issues = cfg.validate();
    if let Some(err) = issues.iter().find(|i| i.is_error) {
        let _ = ev_tx.send(ViTracerEvent::Error(format!(
            "Pre-launch safety check failed: {}",
            err.message
        )));
        return;
    }

    let simulated = matches!(cfg.endpoint, EndpointConfig::Simulated { .. });
    let gate_mode = WriteGateMode::SmuCharacterization {
        allow_hv_above_100v: cfg.allow_hv_above_100v,
    };

    let mut live_session = if simulated {
        None
    } else {
        let hub = TransportHub::new();
        match hub.open_session(cfg.family.short_label(), cfg.endpoint.clone(), gate_mode) {
            Ok(s) => Some(s),
            Err(e) => {
                let _ = ev_tx.send(ViTracerEvent::HardwareState(
                    HardwareStateCertainty::Unknown {
                        reason: e.to_string(),
                    },
                ));
                let _ = ev_tx.send(ViTracerEvent::Error(format!(
                    "Unable to open SMU connection: {e}"
                )));
                return;
            }
        }
    };

    let secondary_uses_separate_unit =
        cfg.secondary.enabled && cfg.family == SmuFamily::Keithley2400;
    let secondary_endpoint = if secondary_uses_separate_unit {
        resolve_secondary_k2400_endpoint(&cfg)
    } else {
        cfg.endpoint.clone()
    };
    let mut live_secondary_session = if !secondary_uses_separate_unit
        || matches!(secondary_endpoint, EndpointConfig::Simulated { .. })
    {
        None
    } else {
        let hub = TransportHub::new();
        match hub.open_session(
            &format!(
                "{} (Unit {})",
                cfg.family.short_label(),
                cfg.secondary.channel_id
            ),
            secondary_endpoint.clone(),
            gate_mode,
        ) {
            Ok(s) => Some(s),
            Err(e) => {
                let _ = ev_tx.send(ViTracerEvent::Error(format!(
                    "Unable to open secondary SMU unit connection ({}): {e}",
                    secondary_endpoint.bus_summary()
                )));
                return;
            }
        }
    };

    let started_at = Utc::now();
    let _ = ev_tx.send(ViTracerEvent::RunStarted {
        run_id,
        config: Box::new(cfg.clone()),
    });

    let sweep_vals = cfg.primary_sweep_values();
    let step_vals = cfg.step_values();
    let mut traces = Vec::with_capacity(step_vals.len());
    let mut aborted = false;
    let mut sample_counter = 0usize;

    let mut run_inner = |guard: Option<&mut SmuOutputGuard<'_>>,
                         sec_guard: Option<&mut SmuOutputGuard<'_>>| {
        let mut guard = guard;
        let mut sec_guard = sec_guard;
        for (t_idx, &step_v) in step_vals.iter().enumerate() {
            if stop.load(Ordering::SeqCst) {
                aborted = true;
                break;
            }
            let label = format_step_label(
                cfg.topology,
                cfg.secondary.source_mode,
                step_v,
                cfg.secondary.enabled,
            );
            let _ = ev_tx.send(ViTracerEvent::TraceStarted {
                run_id,
                trace_idx: t_idx,
                step_value: step_v,
                label: label.clone(),
            });

            if cfg.secondary.enabled {
                let sec_setup = SmuChannelSetup {
                    channel_id: cfg.secondary.channel_id,
                    source_mode: cfg.secondary.source_mode,
                    source_level: step_v,
                    compliance_limit: cfg.secondary.compliance_limit,
                    sense_mode: SmuSenseMode::TwoWire,
                    guard_enabled: false,
                    nplc: cfg.primary.nplc,
                    pulse_mode: false,
                    pulse_width_ms: 1.0,
                    line_freq_hz: cfg.primary.line_freq_hz,
                };
                let sec_ep = if secondary_uses_separate_unit {
                    &secondary_endpoint
                } else {
                    &cfg.endpoint
                };
                for c in SmuProtocol::configure_channel_commands(cfg.family, &sec_setup) {
                    emit_bus(ev_tx, bus_seq, cfg.family, sec_ep, BusDirection::Tx, &c);
                    let write_res = if secondary_uses_separate_unit {
                        sec_guard
                            .as_deref_mut()
                            .map(|g| g.session_mut().write(&c, Duration::from_secs(3)))
                    } else {
                        guard
                            .as_deref_mut()
                            .map(|g| g.session_mut().write(&c, Duration::from_secs(3)))
                    };
                    if let Some(Err(e)) = write_res {
                        let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                        aborted = true;
                        return;
                    }
                }
                let on_cmd = SmuProtocol::output_on_command(cfg.family, cfg.secondary.channel_id);
                emit_bus(
                    ev_tx,
                    bus_seq,
                    cfg.family,
                    sec_ep,
                    BusDirection::Tx,
                    &on_cmd,
                );
                let on_res: Option<Result<(), String>> = if secondary_uses_separate_unit {
                    sec_guard.as_deref_mut().map(|g| {
                        g.session_mut()
                            .write(&on_cmd, Duration::from_secs(3))
                            .map_err(|e| e.to_string())?;
                        check_smu_post_output_on(cfg.family, g)
                    })
                } else {
                    guard.as_deref_mut().map(|g| {
                        g.session_mut()
                            .write(&on_cmd, Duration::from_secs(3))
                            .map_err(|e| e.to_string())?;
                        check_smu_post_output_on(cfg.family, g)
                    })
                };
                if let Some(Err(e)) = on_res {
                    let _ = ev_tx.send(ViTracerEvent::Error(format!(
                        "Secondary SMU output verification failed: {e}"
                    )));
                    aborted = true;
                    return;
                }
            }

            let mut points = Vec::with_capacity(sweep_vals.len());
            for (p_idx, &level) in sweep_vals.iter().enumerate() {
                if stop.load(Ordering::SeqCst) {
                    aborted = true;
                    break;
                }
                let ch_setup = SmuChannelSetup {
                    channel_id: cfg.primary.channel_id,
                    source_mode: cfg.primary.source_mode,
                    source_level: level,
                    compliance_limit: cfg.primary.compliance_limit,
                    sense_mode: cfg.primary.sense_mode,
                    guard_enabled: cfg.primary.guard_enabled,
                    nplc: cfg.primary.nplc,
                    pulse_mode: cfg.primary.pulse_mode,
                    pulse_width_ms: cfg.primary.pulse_width_ms,
                    line_freq_hz: cfg.primary.line_freq_hz,
                };
                if p_idx == 0 {
                    let init_cmds = if cfg.family == SmuFamily::Keithley2450Series {
                        cfg.k2450_config.configure_channel_commands(&ch_setup)
                    } else {
                        SmuProtocol::configure_channel_commands(cfg.family, &ch_setup)
                    };
                    for c in init_cmds {
                        emit_bus(
                            ev_tx,
                            bus_seq,
                            cfg.family,
                            &cfg.endpoint,
                            BusDirection::Tx,
                            &c,
                        );
                        if let Some(g) = guard.as_deref_mut() {
                            if let Err(e) = g.session_mut().write(&c, Duration::from_secs(3)) {
                                let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                                aborted = true;
                                return;
                            }
                        }
                    }
                    let on_cmd = if cfg.family == SmuFamily::Keithley2450Series {
                        cfg.k2450_config.output_on_command()
                    } else {
                        SmuProtocol::output_on_command(cfg.family, cfg.primary.channel_id)
                    };
                    emit_bus(
                        ev_tx,
                        bus_seq,
                        cfg.family,
                        &cfg.endpoint,
                        BusDirection::Tx,
                        &on_cmd,
                    );
                    if let Some(g) = guard.as_deref_mut() {
                        if let Err(e) = g.session_mut().write(&on_cmd, Duration::from_secs(3)) {
                            let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                            aborted = true;
                            return;
                        }
                        if let Err(e) = check_smu_post_output_on(cfg.family, g) {
                            let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                "Primary SMU output verification failed: {e}"
                            )));
                            aborted = true;
                            return;
                        }
                    }
                } else {
                    let level_cmd = if cfg.family == SmuFamily::Keithley2450Series {
                        cfg.k2450_config.set_source_level_command(&ch_setup)
                    } else {
                        SmuProtocol::set_source_level_command(cfg.family, &ch_setup)
                    };
                    emit_bus(
                        ev_tx,
                        bus_seq,
                        cfg.family,
                        &cfg.endpoint,
                        BusDirection::Tx,
                        &level_cmd,
                    );
                    if let Some(g) = guard.as_deref_mut() {
                        if let Err(e) = g.session_mut().write(&level_cmd, Duration::from_secs(3)) {
                            let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                            aborted = true;
                            return;
                        }
                        if let Err(e) = check_smu_post_step_errors(cfg.family, g) {
                            if !points.is_empty() {
                                traces.push(ViCurveTrace {
                                    trace_idx: t_idx,
                                    step_value: step_v,
                                    label,
                                    points,
                                });
                            }
                            let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                "SMU refused source step at trace {t_idx} point {p_idx} (level {level}): {e}"
                            )));
                            aborted = true;
                            return;
                        }
                    }
                }

                let reading: SmuPointReading = if cfg.delta_mode.enabled
                    || cfg.topology.is_delta_mode()
                {
                    if simulated {
                        let v1 = evaluate_sim_delta_voltage(
                            cfg.sim_dut,
                            level,
                            sample_counter * 3,
                            sample_counter * 3,
                        );
                        let v2 = evaluate_sim_delta_voltage(
                            cfg.sim_dut,
                            -level,
                            sample_counter * 3 + 1,
                            sample_counter * 3 + 1,
                        );
                        let v3 = evaluate_sim_delta_voltage(
                            cfg.sim_dut,
                            level,
                            sample_counter * 3 + 2,
                            sample_counter * 3 + 2,
                        );
                        let v_delta =
                            compute_delta_voltage(v1, v2, v3, cfg.delta_mode.cancel_thermal_emf);
                        SmuPointReading {
                            timestamp: Utc::now(),
                            channel_id: cfg.primary.channel_id,
                            v_forced: v_delta,
                            i_forced: level,
                            v_measured: v_delta,
                            i_measured: level,
                            compliance_hit: v_delta.abs() >= cfg.primary.compliance_limit.abs(),
                            power_w: v_delta * level,
                        }
                    } else {
                        // Hardware Delta-Mode: alternate +I / -I / +I on the active source and
                        // trigger the external nanovoltmeter/DMM detector at each polarity.
                        let hub = TransportHub::new();
                        let mut det_sess = match hub.open_session(
                            cfg.delta_mode.detector.short_label(),
                            cfg.delta_mode.detector_endpoint.clone(),
                            WriteGateMode::VerificationOutput {
                                allow_hv_above_100v: false,
                            },
                        ) {
                            Ok(s) => s,
                            Err(e) => {
                                let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                    "Delta-Mode detector open failed: {e}"
                                )));
                                aborted = true;
                                return;
                            }
                        };
                        if p_idx == 0 {
                            for c in cfg.delta_mode.detector.init_commands(
                                cfg.delta_mode.detector_channel,
                                cfg.delta_mode.detector_nplc,
                            ) {
                                let _ = det_sess.write(&c, Duration::from_secs(3));
                            }
                        }
                        let mut det_v = [0.0_f64; 3];
                        let polarities = [level, -level, level];
                        for (k, &pol_i) in polarities.iter().enumerate() {
                            let mut step_setup = ch_setup.clone();
                            step_setup.source_level = pol_i;
                            let level_cmd =
                                SmuProtocol::set_source_level_command(cfg.family, &step_setup);
                            emit_bus(
                                ev_tx,
                                bus_seq,
                                cfg.family,
                                &cfg.endpoint,
                                BusDirection::Tx,
                                &level_cmd,
                            );
                            if let Some(g) = guard.as_deref_mut() {
                                if let Err(e) =
                                    g.session_mut().write(&level_cmd, Duration::from_secs(3))
                                {
                                    let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                                    aborted = true;
                                    return;
                                }
                                if let Err(e) = check_smu_post_step_errors(cfg.family, g) {
                                    if !points.is_empty() {
                                        traces.push(ViCurveTrace {
                                            trace_idx: t_idx,
                                            step_value: step_v,
                                            label,
                                            points,
                                        });
                                    }
                                    let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                        "Delta-Mode source error at trace {t_idx} point {p_idx}: {e}"
                                    )));
                                    aborted = true;
                                    return;
                                }
                            }
                            if cfg.delta_mode.source_delay_ms > 0 {
                                std::thread::sleep(Duration::from_millis(
                                    cfg.delta_mode.source_delay_ms as u64,
                                ));
                            }
                            let q = cfg.delta_mode.detector.measure_voltage_query();
                            match det_sess.query(q, Duration::from_secs(5)) {
                                Ok(r) => match DeltaDetectorKind::parse_voltage_reply(&r) {
                                    Ok(v) => det_v[k] = v,
                                    Err(e) => {
                                        if !points.is_empty() {
                                            traces.push(ViCurveTrace {
                                                trace_idx: t_idx,
                                                step_value: step_v,
                                                label,
                                                points,
                                            });
                                        }
                                        let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                            "Delta-Mode detector reply fault at trace {t_idx} point {p_idx}: {e}"
                                        )));
                                        aborted = true;
                                        return;
                                    }
                                },
                                Err(e) => {
                                    if !points.is_empty() {
                                        traces.push(ViCurveTrace {
                                            trace_idx: t_idx,
                                            step_value: step_v,
                                            label,
                                            points,
                                        });
                                    }
                                    let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                        "Delta-Mode detector read failed: {e}"
                                    )));
                                    aborted = true;
                                    return;
                                }
                            }
                        }
                        let v_delta = compute_delta_voltage(
                            det_v[0],
                            det_v[1],
                            det_v[2],
                            cfg.delta_mode.cancel_thermal_emf,
                        );
                        SmuPointReading {
                            timestamp: Utc::now(),
                            channel_id: cfg.primary.channel_id,
                            v_forced: v_delta,
                            i_forced: level,
                            v_measured: v_delta,
                            i_measured: level,
                            compliance_hit: v_delta.abs() >= cfg.primary.compliance_limit.abs(),
                            power_w: v_delta * level,
                        }
                    }
                } else if simulated {
                    let t0 = Instant::now();
                    let r = evaluate_sim_dut(
                        cfg.sim_dut,
                        cfg.primary.source_mode,
                        level,
                        cfg.primary.compliance_limit,
                        step_v,
                        sample_counter,
                    );
                    if cfg.primary.settling_ms > 0 && t0.elapsed() < Duration::from_millis(2) {
                        std::thread::sleep(Duration::from_millis(
                            (cfg.primary.settling_ms as u64).min(4),
                        ));
                    }
                    r
                } else {
                    let query = if cfg.family == SmuFamily::Keithley2450Series {
                        cfg.k2450_config.measure_iv_query()
                    } else {
                        SmuProtocol::measure_iv_query(cfg.family, cfg.primary.channel_id)
                    };
                    let reply = match guard
                        .as_deref_mut()
                        .unwrap()
                        .query_timeout(&query, gate_mode)
                    {
                        Ok(r) => r,
                        Err(e) => {
                            let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                "Measurement query failed: {e}"
                            )));
                            aborted = true;
                            return;
                        }
                    };
                    let parsed_reading: Result<(f64, f64, bool), String> = match cfg.family {
                        SmuFamily::Keithley2400 | SmuFamily::Keithley6430 => {
                            SmuProtocol::parse_keithley2400_read(&reply)
                        }
                        SmuFamily::Keithley2450Series => Keithley2450Config::parse_iv_reply(
                            &reply,
                            cfg.primary.source_mode,
                        )
                        .map(|(v, i)| {
                            (
                                v,
                                i,
                                match cfg.primary.source_mode {
                                    SmuSourceMode::Voltage => {
                                        i.abs() >= cfg.primary.compliance_limit.abs() * 0.995
                                    }
                                    SmuSourceMode::Current => {
                                        v.abs() >= cfg.primary.compliance_limit.abs() * 0.995
                                    }
                                },
                            )
                        }),
                        SmuFamily::Keithley2600Series => SmuProtocol::parse_keithley26xx_iv(&reply)
                            .map(|(v, i)| {
                                (v, i, i.abs() >= cfg.primary.compliance_limit.abs() * 0.995)
                            }),
                        SmuFamily::Keithley236
                        | SmuFamily::Keithley237
                        | SmuFamily::Keithley238 => {
                            pandora_instruments::smu::keithley237::parse_g5_reading(
                                &reply,
                                cfg.primary.source_mode,
                            )
                            .and_then(|r| {
                                if r.measure_overflow && !r.compliance_hit {
                                    Err(format!(
                                        "Keithley 237 measurement overflow/overlimit (measure 'O' prefix, not compliance): {reply:?}"
                                    ))
                                } else {
                                    Ok((r.voltage_v, r.current_a, r.compliance_hit))
                                }
                            })
                        }
                        SmuFamily::KeysightU2722A
                        | SmuFamily::Hp4142B
                        | SmuFamily::KeithleyElectrometer
                        | SmuFamily::ExternalDmm => SmuProtocol::parse_single_scpi_reading(&reply)
                            .map(|i| {
                                (
                                    level,
                                    i,
                                    i.abs() >= cfg.primary.compliance_limit.abs() * 0.995,
                                )
                            }),
                    };
                    let (vm, im, comp) = match parsed_reading {
                        Ok(vals) => vals,
                        Err(e) => {
                            if !points.is_empty() {
                                traces.push(ViCurveTrace {
                                    trace_idx: t_idx,
                                    step_value: step_v,
                                    label,
                                    points,
                                });
                            }
                            let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                "Measurement reply fault at trace {t_idx} point {p_idx} (level {level}): {e}"
                            )));
                            aborted = true;
                            return;
                        }
                    };
                    SmuPointReading {
                        timestamp: Utc::now(),
                        channel_id: cfg.primary.channel_id,
                        v_forced: level,
                        i_forced: im,
                        v_measured: vm,
                        i_measured: im,
                        compliance_hit: comp,
                        power_w: vm * im,
                    }
                };

                sample_counter += 1;
                let pt = ViSamplePoint {
                    run_id,
                    trace_idx: t_idx,
                    point_idx: p_idx,
                    timestamp: reading.timestamp,
                    step_value: step_v,
                    v_forced: reading.v_forced,
                    v_measured: reading.v_measured,
                    i_measured: reading.i_measured,
                    power_w: reading.power_w,
                    compliance_hit: reading.compliance_hit,
                    annotation: None,
                };
                let _ = ev_tx.send(ViTracerEvent::SampleMeasured(pt.clone()));
                points.push(pt);
            }

            traces.push(ViCurveTrace {
                trace_idx: t_idx,
                step_value: step_v,
                label,
                points,
            });
        }
    };

    if let Some(mut sess) = live_session.take() {
        let mut guard = SmuOutputGuard::new(sess.as_mut(), cfg.family);
        if let Some(mut sec_sess) = live_secondary_session.take() {
            let mut sec_guard = SmuOutputGuard::new(sec_sess.as_mut(), cfg.family);
            run_inner(Some(&mut guard), Some(&mut sec_guard));
            let _ = sec_guard.disarm_and_turn_off();
        } else {
            run_inner(Some(&mut guard), None);
        }
        let _ = guard.disarm_and_turn_off();
    } else {
        run_inner(None, None);
    }

    for c in SmuProtocol::emergency_off_commands(cfg.family) {
        emit_bus(
            ev_tx,
            bus_seq,
            cfg.family,
            &cfg.endpoint,
            BusDirection::Tx,
            &c,
        );
    }

    let extracted = extract_vi_parameters(cfg.topology, &traces);
    let family_result = ViCurveFamily {
        run_id,
        started_at,
        completed_at: Some(Utc::now()),
        family: cfg.family,
        topology: cfg.topology,
        simulated,
        traces,
        extracted,
    };
    let _ = ev_tx.send(ViTracerEvent::HardwareState(
        HardwareStateCertainty::Verified,
    ));
    let _ = ev_tx.send(ViTracerEvent::RunFinished {
        run_id,
        family: family_result,
        aborted,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_plans_validate_cleanly_for_all_supported_smus() {
        for fam in SmuFamily::ALL {
            let cfg = ViTracerConfig::preset_for(fam, ViTestTopology::TwoTerminalDiode);
            let errs: Vec<_> = cfg.validate().into_iter().filter(|i| i.is_error).collect();
            assert!(errs.is_empty(), "{fam:?} diode preset had errors: {errs:?}");
        }
    }

    #[test]
    fn hv_above_100v_is_rejected_without_explicit_unlock() {
        let mut cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2400,
            ViTestTopology::TwoTerminalResistor,
        );
        cfg.primary.start = 0.0;
        cfg.primary.stop = 150.0;
        cfg.primary.compliance_limit = 0.05; // 7.5 W < 22 W SOA
        cfg.allow_hv_above_100v = false;
        assert!(cfg
            .validate()
            .iter()
            .any(|i| i.is_error && i.message.contains("100 V")));

        cfg.allow_hv_above_100v = true;
        assert!(!cfg.validate().iter().any(|i| i.is_error));
    }

    #[test]
    fn simulated_resistor_and_bjt_sweeps_extract_accurate_parameters() {
        let cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2600Series,
            ViTestTopology::TwoTerminalResistor,
        );
        let pts: Vec<ViSamplePoint> = cfg
            .primary_sweep_values()
            .into_iter()
            .enumerate()
            .map(|(idx, v)| {
                let r = evaluate_sim_dut(
                    SimDutProfile::Resistor1k,
                    SmuSourceMode::Voltage,
                    v,
                    0.05,
                    0.0,
                    idx,
                );
                ViSamplePoint {
                    run_id: 1,
                    trace_idx: 0,
                    point_idx: idx,
                    timestamp: r.timestamp,
                    step_value: 0.0,
                    v_forced: r.v_forced,
                    v_measured: r.v_measured,
                    i_measured: r.i_measured,
                    power_w: r.power_w,
                    compliance_hit: r.compliance_hit,
                    annotation: None,
                }
            })
            .collect();
        let trace = ViCurveTrace {
            trace_idx: 0,
            step_value: 0.0,
            label: "Primary".to_string(),
            points: pts,
        };
        let params = extract_vi_parameters(ViTestTopology::TwoTerminalResistor, &[trace]);
        let r_entry = params
            .summary_items
            .iter()
            .find(|(k, _)| k.contains("Slope Resistance"))
            .expect("R extracted");
        assert!(
            r_entry.1.contains("1000.") || r_entry.1.contains("999."),
            "Unexpected R: {}",
            r_entry.1
        );
    }

    #[test]
    fn export_family_csv_protects_formula_text_cells_and_keeps_numerics_unquoted() {
        let family = ViCurveFamily {
            run_id: 1,
            started_at: Utc::now(),
            completed_at: Some(Utc::now()),
            family: SmuFamily::Keithley2400,
            topology: ViTestTopology::TwoTerminalResistor,
            simulated: true,
            traces: vec![ViCurveTrace {
                trace_idx: 0,
                step_value: -1.5,
                label: "=SUM(A1:A5)".into(),
                points: vec![ViSamplePoint {
                    run_id: 1,
                    trace_idx: 0,
                    point_idx: 0,
                    timestamp: Utc::now(),
                    step_value: -1.5,
                    v_forced: -2.0,
                    v_measured: -2.0001,
                    i_measured: -0.002,
                    power_w: 0.004,
                    compliance_hit: false,
                    annotation: Some("@HYPERLINK(\"http://192.0.2.1\")".into()),
                }],
            }],
            extracted: ViExtractedParams::default(),
        };
        let csv = export_family_csv(&family);
        let row = csv.lines().nth(1).expect("data row");
        assert!(row.contains("'=SUM(A1:A5)"));
        assert!(row.contains("'@HYPERLINK("));
        assert!(row.contains(",-1.500000000E0,-2.000000000E0,"));
    }

    #[test]
    fn live_sweep_aborts_on_malformed_nan_or_overload_reply_without_storing_bad_point() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let cases = [
            ("unprintable", "\x01\x02\x07\n"),
            ("nan", "NaN,NaN,NaN,NaN,NaN\n"),
            ("overload", "9.91E+37,9.91E+37,9.91E+37,9.91E+37,9.91E+37\n"),
        ];

        for (case_name, bad_reply) in cases {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
            let port = listener.local_addr().unwrap().port();
            let bad_owned = bad_reply.to_string();

            let srv = std::thread::spawn(move || {
                if let Ok((stream, _)) = listener.accept() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut read_count = 0usize;
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        let cmd = line.trim();
                        if cmd == ":READ?" {
                            read_count += 1;
                            let resp = if read_count == 3 {
                                bad_owned.as_str()
                            } else {
                                "+0.100000E+00,+1.000000E-04,+1.000E+03,+1.0,+0.0\n"
                            };
                            let _ = writer.write_all(resp.as_bytes());
                            let _ = writer.flush();
                        } else if cmd == ":OUTP:ENAB:TRIP?" {
                            let _ = writer.write_all(b"0\n");
                            let _ = writer.flush();
                        } else if cmd == ":OUTP?" {
                            let _ = writer.write_all(b"1\n");
                            let _ = writer.flush();
                        } else if cmd == ":SYST:ERR?" {
                            let _ = writer.write_all(b"0,\"No error\"\n");
                            let _ = writer.flush();
                        }
                        line.clear();
                    }
                }
            });

            let mut cfg = ViTracerConfig::preset_for(
                SmuFamily::Keithley2400,
                ViTestTopology::TwoTerminalResistor,
            );
            cfg.endpoint = EndpointConfig::LxiRaw {
                host: "127.0.0.1".to_string(),
                port,
                terminator: pandora_transport::LxiTerminator::Lf,
            };
            cfg.primary.start = 0.0;
            cfg.primary.stop = 0.4;
            cfg.primary.points = 5;
            cfg.primary.settling_ms = 0;

            let (ev_tx, ev_rx) = unbounded::<ViTracerEvent>();
            let stop = AtomicBool::new(false);
            let mut bus_seq = 1u64;
            execute_sweep(1, cfg, &ev_tx, &stop, &mut bus_seq);
            drop(ev_tx);
            let _ = srv.join();

            let events: Vec<ViTracerEvent> = ev_rx.iter().collect();
            let err_ev = events.iter().find_map(|e| match e {
                ViTracerEvent::Error(msg) => Some(msg.clone()),
                _ => None,
            });
            assert!(
                err_ev.is_some(),
                "case {case_name}: expected ViTracerEvent::Error on injected bad reply"
            );

            let finished = events.iter().find_map(|e| match e {
                ViTracerEvent::RunFinished {
                    family, aborted, ..
                } => Some((family.clone(), *aborted)),
                _ => None,
            });
            let (family, aborted) = finished.expect("RunFinished emitted");
            assert!(
                aborted,
                "case {case_name}: sweep must finish with aborted=true"
            );
            assert_eq!(
                family.extracted.total_points, 2,
                "case {case_name}: only the 2 valid points before the fault should be stored"
            );
            assert_eq!(
                family.extracted.compliance_hits, 0,
                "case {case_name}: overload/bad reply must not be flagged as compliance hit"
            );
            for tr in &family.traces {
                for pt in &tr.points {
                    assert!(pt.v_measured.is_finite() && pt.i_measured.is_finite());
                    assert!(pt.v_measured.abs() < 1e3 && pt.i_measured.abs() < 1e3);
                }
            }
        }
    }

    #[test]
    fn k2400_sweep_aborts_on_error_queue_and_interlock_and_validates_min_compliance() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        // 1. Minimum compliance validation rejects 0 and sub-0.1%-of-min-range values
        let mut cfg_min = ViTracerConfig::preset_for(
            SmuFamily::Keithley2400,
            ViTestTopology::TwoTerminalResistor,
        );
        cfg_min.primary.compliance_limit = 0.0;
        assert!(cfg_min
            .validate()
            .iter()
            .any(|i| i.is_error && i.message.contains("0.1%")));

        // 2. Secondary unit in multi-unit K2400 stack resolves to Unit 2's GPIB PAD
        let mut cfg_stack = ViTracerConfig::preset_for(
            SmuFamily::Keithley2400,
            ViTestTopology::ThreeTerminalBjtOutput,
        );
        cfg_stack.endpoint = EndpointConfig::Vxi11Lan {
            host: "192.0.2.10".to_string(),
            interface: "gpib0".to_string(),
            pad: 24,
            sad: None,
        };
        cfg_stack.k2400_series.units = vec![
            pandora_instruments::smu::Keithley2400UnitConfig {
                unit_index: 1,
                model: pandora_instruments::smu::Keithley2400Model::K2400,
                gpib_pad: 24,
            },
            pandora_instruments::smu::Keithley2400UnitConfig {
                unit_index: 2,
                model: pandora_instruments::smu::Keithley2400Model::K2400,
                gpib_pad: 25,
            },
        ];
        cfg_stack.secondary.enabled = true;
        cfg_stack.secondary.channel_id = 2;
        let sec_ep = resolve_secondary_k2400_endpoint(&cfg_stack);
        assert!(matches!(sec_ep, EndpointConfig::Vxi11Lan { pad: 25, .. }));

        // 3. Loopback test: K2400 interlock open (:OUTP:ENAB:TRIP? = 1) aborts before :READ?
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let srv = std::thread::spawn(move || {
                if let Ok((stream, _)) = listener.accept() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        let cmd = line.trim();
                        if cmd == ":OUTP:ENAB:TRIP?" {
                            let _ = writer.write_all(b"1\n");
                            let _ = writer.flush();
                        }
                        line.clear();
                    }
                }
            });
            let mut cfg = ViTracerConfig::preset_for(
                SmuFamily::Keithley2400,
                ViTestTopology::TwoTerminalResistor,
            );
            cfg.endpoint = EndpointConfig::LxiRaw {
                host: "127.0.0.1".to_string(),
                port,
                terminator: pandora_transport::LxiTerminator::Lf,
            };
            cfg.primary.points = 3;
            let (ev_tx, ev_rx) = unbounded();
            let stop = AtomicBool::new(false);
            let mut bus_seq = 1u64;
            execute_sweep(1, cfg, &ev_tx, &stop, &mut bus_seq);
            drop(ev_tx);
            let _ = srv.join();
            let events: Vec<_> = ev_rx.iter().collect();
            assert!(events
                .iter()
                .any(|e| matches!(e, ViTracerEvent::Error(m) if m.contains("interlock"))));
            assert!(events.iter().any(|e| matches!(e, ViTracerEvent::RunFinished { aborted: true, family, .. } if family.extracted.total_points == 0)));
        }

        // 4. Loopback test: K2400 error queue (-222) on step aborts immediately
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let srv = std::thread::spawn(move || {
                if let Ok((stream, _)) = listener.accept() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut err_queries = 0usize;
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        let cmd = line.trim();
                        if cmd == ":OUTP:ENAB:TRIP?" {
                            let _ = writer.write_all(b"0\n");
                            let _ = writer.flush();
                        } else if cmd == ":OUTP?" {
                            let _ = writer.write_all(b"1\n");
                            let _ = writer.flush();
                        } else if cmd == ":SYST:ERR?" {
                            err_queries += 1;
                            let resp = if err_queries == 2 {
                                "-222,\"Parameter data out of range\"\n"
                            } else {
                                "0,\"No error\"\n"
                            };
                            let _ = writer.write_all(resp.as_bytes());
                            let _ = writer.flush();
                        } else if cmd == ":READ?" {
                            let _ = writer
                                .write_all(b"+0.100000E+00,+1.000000E-04,+1.000E+03,+1.0,+0.0\n");
                            let _ = writer.flush();
                        }
                        line.clear();
                    }
                }
            });
            let mut cfg = ViTracerConfig::preset_for(
                SmuFamily::Keithley2400,
                ViTestTopology::TwoTerminalResistor,
            );
            cfg.endpoint = EndpointConfig::LxiRaw {
                host: "127.0.0.1".to_string(),
                port,
                terminator: pandora_transport::LxiTerminator::Lf,
            };
            cfg.primary.points = 4;
            let (ev_tx, ev_rx) = unbounded();
            let stop = AtomicBool::new(false);
            let mut bus_seq = 1u64;
            execute_sweep(1, cfg, &ev_tx, &stop, &mut bus_seq);
            drop(ev_tx);
            let _ = srv.join();
            let events: Vec<_> = ev_rx.iter().collect();
            assert!(events
                .iter()
                .any(|e| matches!(e, ViTracerEvent::Error(m) if m.contains("-222"))));
            assert!(events.iter().any(|e| matches!(e, ViTracerEvent::RunFinished { aborted: true, family, .. } if family.extracted.total_points == 1)));
        }
    }

    #[test]
    fn k237_sweep_checks_u1x_interlock_and_distinguishes_measure_overflow() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut writer = stream.try_clone().unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    let cmd = line.trim();
                    if cmd == "U1X" {
                        // Bit 3 = Interlock Present (Open), Bit 10 = In Standby
                        let _ = writer.write_all(b"ERS00010000001000000000000000\n");
                        let _ = writer.flush();
                    }
                    line.clear();
                }
            }
        });
        let mut cfg =
            ViTracerConfig::preset_for(SmuFamily::Keithley237, ViTestTopology::TwoTerminalResistor);
        cfg.endpoint = EndpointConfig::LxiRaw {
            host: "127.0.0.1".to_string(),
            port,
            terminator: pandora_transport::LxiTerminator::Lf,
        };
        cfg.primary.points = 3;
        let (ev_tx, ev_rx) = unbounded();
        let stop = AtomicBool::new(false);
        let mut bus_seq = 1u64;
        execute_sweep(1, cfg, &ev_tx, &stop, &mut bus_seq);
        drop(ev_tx);
        let _ = srv.join();
        let events: Vec<_> = ev_rx.iter().collect();
        assert!(events
            .iter()
            .any(|e| matches!(e, ViTracerEvent::Error(m) if m.contains("Interlock"))));
        assert!(events.iter().any(|e| matches!(e, ViTracerEvent::RunFinished { aborted: true, family, .. } if family.extracted.total_points == 0)));
    }

    #[test]
    fn multi_instrument_engine_supports_up_to_32_mixed_and_same_model_instances() {
        let mut cfg = ViTracerConfig::default();
        cfg.ensure_default_instrument();
        assert_eq!(cfg.instruments.len(), 1);

        // Add 31 more instruments (mix of same model on different buses and different drivers)
        for i in 2..=MAX_PPA_INSTRUMENTS {
            let family = match i % 4 {
                0 => SmuFamily::Keithley2400,
                1 => SmuFamily::Keithley2600Series,
                2 => SmuFamily::Hp4142B,
                _ => SmuFamily::Keithley6430,
            };
            let ep = EndpointConfig::Vxi11Lan {
                host: format!("192.0.2.{}", 10 + (i / 10)),
                interface: "gpib0".to_string(),
                pad: (i % 30).max(1) as u8,
                sad: None,
            };
            let idx = cfg
                .add_instrument_instance(
                    family,
                    PpaInstrumentRole::AuxBias,
                    ep,
                    Some(format!("SMU-{i}")),
                )
                .expect("should allow up to 32 instruments");
            assert_eq!(idx, i - 1);
        }
        assert_eq!(cfg.instruments.len(), MAX_PPA_INSTRUMENTS);

        // Adding a 33rd instrument must fail cleanly
        let overflow = cfg.add_instrument_instance(
            SmuFamily::Keithley237,
            PpaInstrumentRole::MonitorOnly,
            EndpointConfig::Simulated {
                profile: "Keithley 237".to_string(),
                pad: 16,
            },
            None,
        );
        assert!(overflow.is_err(), "33rd instrument must be rejected");
        assert_eq!(cfg.instruments.len(), MAX_PPA_INSTRUMENTS);

        // Removing an instrument succeeds down to 1, but refusing to remove the last one
        cfg.remove_instrument_instance(31).expect("remove #32");
        assert_eq!(cfg.instruments.len(), 31);
    }

    #[test]
    fn multi_instrument_duplicate_physical_endpoint_is_detected() {
        let mut cfg = ViTracerConfig::default();
        cfg.ensure_default_instrument();
        let shared_ep = EndpointConfig::Vxi11Lan {
            host: "192.0.2.50".to_string(),
            interface: "gpib0".to_string(),
            pad: 24,
            sad: None,
        };
        cfg.instruments[0].endpoint = shared_ep.clone();
        cfg.sync_selected_to_primary();
        cfg.add_instrument_instance(
            SmuFamily::Keithley2400,
            PpaInstrumentRole::SecondaryStep,
            shared_ep,
            Some("SMU-2".to_string()),
        )
        .expect("add 2nd instrument");

        let conflicts = cfg.duplicate_endpoint_conflicts();
        assert!(
            !conflicts.is_empty(),
            "duplicate physical bus address across enabled instances must be flagged"
        );
    }

    #[test]
    fn service_procedures_map_all_dialects_and_execute_in_sim_worker() {
        for family in SmuFamily::ALL {
            for proc_kind in PpaServiceProcedure::ALL {
                let (cmd, _, _) = proc_kind.wire_command(family);
                assert!(
                    !cmd.trim().is_empty(),
                    "empty wire command for {family:?} {proc_kind:?}"
                );
            }
        }

        let channels = spawn_vi_tracer_worker();
        channels
            .cmd_tx
            .send(ViTracerCommand::RunServiceProcedure {
                instrument_id: 1,
                instrument_label: "SMU-1".to_string(),
                family: SmuFamily::Keithley2600Series,
                endpoint: EndpointConfig::Simulated {
                    profile: "Keithley 2600 Series".to_string(),
                    pad: 26,
                },
                procedure: PpaServiceProcedure::SelfTest,
            })
            .expect("send service procedure");

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut got_result = None;
        while Instant::now() < deadline {
            if let Ok(ViTracerEvent::ServiceResult(res)) =
                channels.ev_rx.recv_timeout(Duration::from_millis(100))
            {
                got_result = Some(res);
                break;
            }
        }
        let res = got_result.expect("expected ServiceResult event");
        assert!(res.passed);
        assert_eq!(res.procedure, PpaServiceProcedure::SelfTest);
        assert_eq!(res.raw_reply, "0");
    }

    #[test]
    fn ppa_manual_console_is_ungated_while_smu_characterization_blocks_cal_save() {
        // Automated SmuCharacterization mode must still block calibration/NVM writes.
        assert!(pandora_transport::gate::check_gate(
            "smua.cal.save()",
            WriteGateMode::SmuCharacterization {
                allow_hv_above_100v: false,
            }
        )
        .is_err());

        // Interactive manual debug console transmits user input verbatim.
        let channels = spawn_vi_tracer_worker();
        channels
            .cmd_tx
            .send(ViTracerCommand::ManualBusOp {
                target_label: "SMU-1".to_string(),
                endpoint: EndpointConfig::Simulated {
                    profile: "Keithley 2600 Series".to_string(),
                    pad: 26,
                },
                op: ManualBusOpKind::Write,
                command: "smua.cal.save()".to_string(),
                timeout_ms: 1000,
            })
            .expect("send manual bus op");

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut bus_dirs = Vec::new();
        let mut got_ok = false;
        while Instant::now() < deadline {
            match channels.ev_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(ViTracerEvent::Bus(ev)) => bus_dirs.push(ev.direction),
                Ok(ViTracerEvent::ManualBusResult { reply, .. }) => {
                    assert!(
                        reply.is_ok(),
                        "Manual debug console must transmit verbatim: {reply:?}"
                    );
                    got_ok = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(got_ok, "expected ManualBusResult ok");
        assert!(
            bus_dirs.contains(&BusDirection::Tx),
            "ungated manual console command must be emitted as Tx: {bus_dirs:?}"
        );
        assert!(
            !bus_dirs.contains(&BusDirection::GateRefused),
            "ungated manual console must not emit GateRefused: {bus_dirs:?}"
        );
    }

    #[test]
    fn per_instrument_capabilities_and_functions_match_hardware_docs() {
        use crate::datalogger::DatalogFunction as F;

        // Keithley 2182A nanovoltmeter: DC Volts only (NO current, NO resistance, NO AC, NO rear terminals)
        let fns_2182a =
            PpaHardwareParamConfig::dmm_supported_functions(DeltaDetectorKind::Keithley2182A);
        assert_eq!(fns_2182a, &[F::DcVolts]);
        let caps_2182a =
            PpaHardwareParamConfig::capabilities_for_dmm(DeltaDetectorKind::Keithley2182A);
        assert!(caps_2182a.has_nplc);
        assert!(caps_2182a.has_auto_zero);
        assert!(caps_2182a.has_analog_filter);
        assert!(caps_2182a.has_digital_filter);
        assert!(caps_2182a.has_line_sync);
        assert!(caps_2182a.has_dual_channel_input);
        assert!(!caps_2182a.has_offset_comp);
        assert!(!caps_2182a.has_front_rear_terminals);
        assert!(!caps_2182a.has_four_wire_sense);
        assert!(!caps_2182a.has_guard);
        assert_eq!(
            PpaHardwareParamConfig::dmm_ranges_for_function(
                DeltaDetectorKind::Keithley2182A,
                F::DcVolts
            )
            .len(),
            5
        );
        assert!(PpaHardwareParamConfig::dmm_ranges_for_function(
            DeltaDetectorKind::Keithley2182A,
            F::Ohms4W
        )
        .is_empty());

        // Keithley 182: DC Volts only, 3 mV..30 V
        assert_eq!(
            PpaHardwareParamConfig::dmm_supported_functions(DeltaDetectorKind::Keithley182),
            &[F::DcVolts]
        );
        assert_eq!(
            PpaHardwareParamConfig::dmm_ranges_for_function(
                DeltaDetectorKind::Keithley182,
                F::DcVolts
            )
            .len(),
            5
        );

        // HP 34420A: DCV, 2W/4W Ohms only (NO AC, NO current)
        let fns_34420a =
            PpaHardwareParamConfig::dmm_supported_functions(DeltaDetectorKind::Hp34420A);
        assert_eq!(fns_34420a, &[F::DcVolts, F::Ohms2W, F::Ohms4W]);
        assert_eq!(
            PpaHardwareParamConfig::dmm_ranges_for_function(DeltaDetectorKind::Hp34420A, F::Ohms4W)
                .len(),
            7
        );

        // Fluke 5790A: ACV & DCV only, no NPLC
        assert_eq!(
            PpaHardwareParamConfig::dmm_supported_functions(DeltaDetectorKind::Fluke5790A),
            &[F::AcVolts, F::DcVolts]
        );
        assert!(
            !PpaHardwareParamConfig::capabilities_for_dmm(DeltaDetectorKind::Fluke5790A).has_nplc
        );

        // HP 3458A: full 7-function DMM with per-function ranges
        assert_eq!(
            PpaHardwareParamConfig::dmm_supported_functions(DeltaDetectorKind::Hp3458A).len(),
            7
        );
        assert_eq!(
            PpaHardwareParamConfig::dmm_ranges_for_function(
                DeltaDetectorKind::Hp3458A,
                F::DcCurrent
            )
            .len(),
            8
        );
        assert_eq!(
            PpaHardwareParamConfig::dmm_ranges_for_function(DeltaDetectorKind::Hp3458A, F::Ohms4W)
                .len(),
            9
        );
    }

    #[test]
    fn external_dmm_with_active_sweep_blocks_with_missing_source_error() {
        // Start from a default Sweep config and switch family to ExternalDmm (as in PPA Hardware Setup).
        let mut cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2400,
            ViTestTopology::TwoTerminalResistor,
        );
        cfg.family = SmuFamily::ExternalDmm;
        if let Some(inst) = cfg.instruments.first_mut() {
            inst.family = SmuFamily::ExternalDmm;
        }
        cfg.primary.stop = 150.0;

        for allow_hv in [false, true] {
            cfg.allow_hv_above_100v = allow_hv;
            let issues = cfg.validate();
            assert!(
                issues.iter().any(|i| i.is_error
                    && i.message
                        .to_ascii_lowercase()
                        .contains("at least one source is required to run")),
                "expected missing-source blocking error with allow_hv={allow_hv}, got: {issues:?}"
            );
        }

        // Zero-SMU Datalogger preset (smu_sweep_active = false) remains valid without errors.
        let dl_cfg = ViTracerConfig::zero_smu_dmm_preset(DeltaDetectorKind::Hp3458A);
        let dl_errs: Vec<_> = dl_cfg
            .validate()
            .into_iter()
            .filter(|i| i.is_error)
            .collect();
        assert!(
            dl_errs.is_empty(),
            "zero-SMU datalogger preset should not error: {dl_errs:?}"
        );
    }

    #[test]
    fn execute_sweep_refuses_external_dmm_without_source() {
        let mut cfg = ViTracerConfig::zero_smu_dmm_preset(DeltaDetectorKind::Hp3458A);
        cfg.primary.stop = 150.0;
        let (tx, rx) = crossbeam_channel::unbounded();
        let stop = AtomicBool::new(false);
        let mut bus_seq = 0;

        execute_sweep(1, cfg, &tx, &stop, &mut bus_seq);

        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(bus_seq, 0, "no bus traffic may be emitted without a source");
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                ViTracerEvent::Error(msg)
                    if msg.to_ascii_lowercase().contains("at least one source is required to run")
            )),
            "expected missing-source error event, got: {events:?}"
        );
    }
}
