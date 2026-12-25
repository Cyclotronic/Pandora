//! Temperature controller (TEC / airbath) and reference thermometer drivers for
//! **Pandora Parametric Analyzer (Pandora-PPA)** thermal sweeps and TC characterization.
//!
//! Phase 1 supported hardware:
//! - **Keithley 2510 / 2510-AT** TEC SourceMeter (SCPI over GPIB / VXI-11 / VISA / Prologix / LXI)
//! - **Arroyo 5300 Series (5305 / 5310)** TECSource controller (SCPI over USB-VCP / LXI / VISA)
//! - **Fluke / Hart Scientific 1529 Chub-E4** 4-channel standards thermometer (`READ? 1..4`)
//! - **Deterministic Thermal Chamber Simulator** (`SimThermalChamber`) for offline & CI verification.
//!
//! # Safety Boundaries
//! - Hardware protection limits (`temp_low_c`, `temp_high_c`, `curr_limit_a`, `volt_limit_v`) are
//!   validated and programmed into the TEC controller *before* output is enabled.
//! - Target setpoints outside `[temp_low_c, temp_high_c]` are rejected before any bus write.
//! - Emergency output disable (`:OUTP OFF` on Keithley 2510, `TEC:OUT 0` on Arroyo 5300) is
//!   always sent on stop, abort, or error and is permitted in every `WriteGateMode`.

use pandora_transport::{GpibSession, TransportError};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

/// Default SCPI I/O timeout for thermal controllers and thermometers.
pub const THERMAL_IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
pub enum ThermalDriverError {
    #[error("transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("safety limit violation: {0}")]
    SafetyViolation(String),
    #[error("invalid response from {instrument}: `{raw}`")]
    ParseError { instrument: String, raw: String },
    #[error("invalid channel {0} (Fluke 1529 supports channels 1..=4)")]
    InvalidChannel(u8),
}

/// Supported Phase 1 TEC / airbath temperature controllers.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TecControllerKind {
    #[default]
    Keithley2510,
    Arroyo5300,
}

impl TecControllerKind {
    pub const ALL: [Self; 2] = [Self::Keithley2510, Self::Arroyo5300];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Keithley2510 => "Keithley 2510 / 2510-AT TEC SourceMeter",
            Self::Arroyo5300 => "Arroyo 5300 Series (5305/5310) TECSource",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Keithley2510 => "Keithley 2510",
            Self::Arroyo5300 => "Arroyo 5300",
        }
    }

    pub const fn default_gpib_pad(self) -> u8 {
        match self {
            Self::Keithley2510 => 25,
            Self::Arroyo5300 => 15,
        }
    }
}

/// Selectable reference temperature sensor for live plotting, TC regression, and box-method calculations.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ThermalReferenceSensor {
    /// TEC controller internal process-value (PV) temperature sensor.
    #[default]
    TecInternal,
    /// Fluke 1529 Chub-E4 channel 1..=4.
    Fluke1529Ch1,
    Fluke1529Ch2,
    Fluke1529Ch3,
    Fluke1529Ch4,
    /// Laboratory ambient THP sensor (e.g., Fluke 1620 / BME280 / environmental monitor).
    AmbientThp,
}

impl ThermalReferenceSensor {
    pub const ALL: [Self; 6] = [
        Self::TecInternal,
        Self::Fluke1529Ch1,
        Self::Fluke1529Ch2,
        Self::Fluke1529Ch3,
        Self::Fluke1529Ch4,
        Self::AmbientThp,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::TecInternal => "TEC Controller Internal PV",
            Self::Fluke1529Ch1 => "Fluke 1529 Ch 1",
            Self::Fluke1529Ch2 => "Fluke 1529 Ch 2",
            Self::Fluke1529Ch3 => "Fluke 1529 Ch 3",
            Self::Fluke1529Ch4 => "Fluke 1529 Ch 4",
            Self::AmbientThp => "Ambient THP Sensor",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::TecInternal => "TEC PV",
            Self::Fluke1529Ch1 => "F1529 CH1",
            Self::Fluke1529Ch2 => "F1529 CH2",
            Self::Fluke1529Ch3 => "F1529 CH3",
            Self::Fluke1529Ch4 => "F1529 CH4",
            Self::AmbientThp => "Ambient THP",
        }
    }
}

/// PID loop tuning parameters for a TEC controller.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct TecPidParams {
    pub kp: f64,
    pub ki: f64,
    pub kd: f64,
}

impl Default for TecPidParams {
    fn default() -> Self {
        Self {
            kp: 330.0,
            ki: 0.05,
            kd: 0.2,
        }
    }
}

/// Mandatory hardware safety envelope enforced before TEC output is enabled.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct TecSafetyLimits {
    /// Minimum permitted chamber/TEC temperature in °C.
    pub temp_low_c: f64,
    /// Maximum permitted chamber/TEC temperature in °C.
    pub temp_high_c: f64,
    /// Maximum TEC drive current magnitude in Amperes.
    pub curr_limit_a: f64,
    /// Maximum TEC drive voltage magnitude in Volts.
    pub volt_limit_v: f64,
}

impl Default for TecSafetyLimits {
    fn default() -> Self {
        Self {
            temp_low_c: 5.0,
            temp_high_c: 65.0,
            curr_limit_a: 3.15,
            volt_limit_v: 10.0,
        }
    }
}

impl TecSafetyLimits {
    pub fn validate(&self) -> Result<(), ThermalDriverError> {
        if !self.temp_low_c.is_finite() || !self.temp_high_c.is_finite() {
            return Err(ThermalDriverError::SafetyViolation(
                "temperature limits must be finite".into(),
            ));
        }
        if self.temp_low_c >= self.temp_high_c {
            return Err(ThermalDriverError::SafetyViolation(format!(
                "temp_low_c ({:.2} °C) must be strictly less than temp_high_c ({:.2} °C)",
                self.temp_low_c, self.temp_high_c
            )));
        }
        if self.temp_low_c < -50.0 || self.temp_high_c > 150.0 {
            return Err(ThermalDriverError::SafetyViolation(format!(
                "temperature limits [{:.2}, {:.2}] °C exceed safe TEC envelope [-50, 150] °C",
                self.temp_low_c, self.temp_high_c
            )));
        }
        if !self.curr_limit_a.is_finite() || self.curr_limit_a <= 0.0 || self.curr_limit_a > 12.0 {
            return Err(ThermalDriverError::SafetyViolation(format!(
                "curr_limit_a ({:.3} A) must be within (0, 12] A",
                self.curr_limit_a
            )));
        }
        if !self.volt_limit_v.is_finite() || self.volt_limit_v <= 0.0 || self.volt_limit_v > 24.0 {
            return Err(ThermalDriverError::SafetyViolation(format!(
                "volt_limit_v ({:.2} V) must be within (0, 24] V",
                self.volt_limit_v
            )));
        }
        Ok(())
    }

    pub fn validate_setpoint(&self, target_c: f64) -> Result<(), ThermalDriverError> {
        self.validate()?;
        if !target_c.is_finite() || target_c < self.temp_low_c || target_c > self.temp_high_c {
            return Err(ThermalDriverError::SafetyViolation(format!(
                "setpoint {target_c:.3} °C is outside safety limits [{:.2}, {:.2}] °C",
                self.temp_low_c, self.temp_high_c
            )));
        }
        Ok(())
    }
}

/// Live telemetry snapshot from a TEC controller.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct TecLiveReading {
    pub setpoint_c: f64,
    pub process_temp_c: f64,
    pub tec_current_a: f64,
    pub tec_voltage_v: Option<f64>,
    pub output_enabled: bool,
}

/// Manual-verified discrete resistance ranges for Keithley 2510 / 2510-AT RTD & Thermistor inputs.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2510ResistanceRange {
    Ohm100,
    Ohm1k,
    Ohm10k,
    Ohm100k,
    Ohm1M,
}

impl Keithley2510ResistanceRange {
    pub const RTD_RANGES: [Self; 3] = [Self::Ohm100, Self::Ohm1k, Self::Ohm10k];
    pub const THERM_RANGES: [Self; 5] = [
        Self::Ohm100,
        Self::Ohm1k,
        Self::Ohm10k,
        Self::Ohm100k,
        Self::Ohm1M,
    ];

    pub const fn ohms(self) -> f64 {
        match self {
            Self::Ohm100 => 100.0,
            Self::Ohm1k => 1_000.0,
            Self::Ohm10k => 10_000.0,
            Self::Ohm100k => 100_000.0,
            Self::Ohm1M => 1_000_000.0,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ohm100 => "100 Ω",
            Self::Ohm1k => "1 kΩ",
            Self::Ohm10k => "10 kΩ",
            Self::Ohm100k => "100 kΩ",
            Self::Ohm1M => "1 MΩ",
        }
    }

    pub fn nearest(ohms: f64) -> Self {
        if ohms <= 300.0 {
            Self::Ohm100
        } else if ohms <= 3_000.0 {
            Self::Ohm1k
        } else if ohms <= 30_000.0 {
            Self::Ohm10k
        } else if ohms <= 300_000.0 {
            Self::Ohm100k
        } else {
            Self::Ohm1M
        }
    }
}

/// Manual-verified discrete sensor excitation currents for Keithley 2510 / 2510-AT (`:SENS:TEMP:CURR`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2510Excitation {
    Ua10,
    Ua100,
    Ua833,
    Ma1,
}

impl Keithley2510Excitation {
    pub const RTD_CURRENTS: [Self; 2] = [Self::Ua100, Self::Ua833];
    pub const THERM_CURRENTS: [Self; 3] = [Self::Ua10, Self::Ua100, Self::Ma1];

    pub const fn amps(self) -> f64 {
        match self {
            Self::Ua10 => 1.0e-5,
            Self::Ua100 => 1.0e-4,
            Self::Ua833 => 8.333e-4,
            Self::Ma1 => 1.0e-3,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ua10 => "10 µA",
            Self::Ua100 => "100 µA",
            Self::Ua833 => "833.3 µA (RTD Std)",
            Self::Ma1 => "1 mA",
        }
    }

    pub fn nearest(amps: f64) -> Self {
        if amps <= 3e-5 {
            Self::Ua10
        } else if amps <= 3e-4 {
            Self::Ua100
        } else if amps <= 9.2e-4 {
            Self::Ua833
        } else {
            Self::Ma1
        }
    }
}

/// Transducer configuration for Keithley 2510 / 2510-AT.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2510Transducer {
    /// Platinum RTD (e.g. PT1000 / PT100) with Callendar-Van Dusen constants.
    Rtd {
        range_ohms: f64,
        current_a: f64,
        alpha: f64,
        beta: f64,
        delta: f64,
        four_wire: bool,
    },
    /// NTC Thermistor (e.g. 10 kOhm YSI 44006) with Steinhart-Hart A, B, C constants.
    Thermistor {
        range_ohms: f64,
        current_a: f64,
        steinhart_a: f64,
        steinhart_b: f64,
        steinhart_c: f64,
        four_wire: bool,
    },
}

impl Default for Keithley2510Transducer {
    fn default() -> Self {
        Self::Rtd {
            range_ohms: 1000.0,
            current_a: 8.333e-4,
            alpha: 0.00385,
            beta: 0.10863,
            delta: 1.49999,
            four_wire: true,
        }
    }
}

impl Keithley2510Transducer {
    /// Standard 10 kOhm YSI-44006 thermistor preset.
    pub fn ysi44006_10k() -> Self {
        Self::Thermistor {
            range_ohms: 10_000.0,
            current_a: 1.0e-4,
            steinhart_a: 1.032e-3,
            steinhart_b: 2.387e-4,
            steinhart_c: 1.580e-7,
            four_wire: false,
        }
    }
}

/// Documented source/control mode for Keithley 2510 / 2510-AT (`:SOUR:FUNC:MODE`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2510ControlMode {
    #[default]
    Temperature,
    Current,
    Voltage,
    Resistance,
}

impl Keithley2510ControlMode {
    pub const ALL: [Self; 4] = [
        Self::Temperature,
        Self::Current,
        Self::Voltage,
        Self::Resistance,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Temperature => "Temperature (PID)",
            Self::Current => "Constant Current (I)",
            Self::Voltage => "Constant Voltage (V)",
            Self::Resistance => "Constant Resistance (R)",
        }
    }

    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Temperature => "TEMP",
            Self::Current => "CURR",
            Self::Voltage => "VOLT",
            Self::Resistance => "RES",
        }
    }
}

/// Documented output-off state for Keithley 2510 / 2510-AT (`:OUTP:SMOD`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2510OutputOffMode {
    #[default]
    Normal,
    HighImpedance,
    Zero,
}

impl Keithley2510OutputOffMode {
    pub const ALL: [Self; 3] = [Self::Normal, Self::HighImpedance, Self::Zero];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal (0 V / 0 A)",
            Self::HighImpedance => "High-Z (Relay Open)",
            Self::Zero => "Zero (Shorted)",
        }
    }

    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Normal => "NORM",
            Self::HighImpedance => "HIMP",
            Self::Zero => "ZERO",
        }
    }
}

/// Configuration for the Keithley 2510 / 2510-AT TEC SourceMeter driver.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Keithley2510Config {
    pub transducer: Keithley2510Transducer,
    pub pid: TecPidParams,
    pub limits: TecSafetyLimits,
    /// Control mode (`TEMP`, `CURR`, `VOLT`, `RES`).
    #[serde(default)]
    pub control_mode: Keithley2510ControlMode,
    /// Output-off relay/state mode (`NORM`, `HIMP`, `ZERO`).
    #[serde(default)]
    pub output_off_mode: Keithley2510OutputOffMode,
    /// Open-sensor-lead fault detector (`:SENS:TEMP:OPEN:STAT ON|OFF`).
    #[serde(default = "default_true_thermal")]
    pub open_lead_detect: bool,
    /// Cable resistance compensation in Ohms (`0.0..=10.0`).
    #[serde(default)]
    pub cable_resistance_ohms: f64,
    /// Integration time in NPLC (`0.01, 0.1, 1.0, 5.0, 10.0`).
    #[serde(default = "default_one")]
    pub nplc: f64,
    /// Auto-Zero state (`:SYST:AZER:STAT`).
    #[serde(default = "default_true_thermal")]
    pub auto_zero: bool,
    /// Line synchronization (`:SYST:LSYN:STAT`).
    #[serde(default)]
    pub line_sync: bool,
    /// Digital averaging filter enable & count (`:SENS:AVER:STAT`, `:SENS:AVER:COUN`).
    #[serde(default)]
    pub filter_enabled: bool,
    #[serde(default = "default_k2510_filter_count")]
    pub filter_count: u8,
    /// Optional user calibration offset (°C) applied to sensor readout.
    #[serde(default)]
    pub sensor_cal_offset_c: f64,
    /// Optional user calibration scale gain (default `1.0`).
    #[serde(default = "default_one")]
    pub sensor_cal_gain: f64,
    /// Sensor resistance low/high fault limits (Ohms).
    #[serde(default = "default_sensor_min_ohm")]
    pub sensor_min_ohms: f64,
    #[serde(default = "default_sensor_max_ohm")]
    pub sensor_max_ohms: f64,
}

fn default_true_thermal() -> bool {
    true
}

fn default_k2510_filter_count() -> u8 {
    10
}

fn default_one() -> f64 {
    1.0
}

fn default_sensor_min_ohm() -> f64 {
    10.0
}

fn default_sensor_max_ohm() -> f64 {
    100_000.0
}

impl Default for Keithley2510Config {
    fn default() -> Self {
        Self {
            transducer: Keithley2510Transducer::default(),
            pid: TecPidParams::default(),
            limits: TecSafetyLimits::default(),
            control_mode: Keithley2510ControlMode::Temperature,
            output_off_mode: Keithley2510OutputOffMode::Normal,
            open_lead_detect: true,
            cable_resistance_ohms: 0.0,
            nplc: 1.0,
            auto_zero: true,
            line_sync: false,
            filter_enabled: false,
            filter_count: 10,
            sensor_cal_offset_c: 0.0,
            sensor_cal_gain: 1.0,
            sensor_min_ohms: 10.0,
            sensor_max_ohms: 100_000.0,
        }
    }
}

/// Typed SCPI driver for the **Keithley 2510 / 2510-AT TEC SourceMeter**.
pub struct Keithley2510Driver<'a> {
    session: &'a mut dyn GpibSession,
    config: Keithley2510Config,
    timeout: Duration,
}

impl<'a> Keithley2510Driver<'a> {
    pub fn new(session: &'a mut dyn GpibSession, config: Keithley2510Config) -> Self {
        Self {
            session,
            config,
            timeout: THERMAL_IO_TIMEOUT,
        }
    }

    pub fn identify(&mut self) -> Result<String, ThermalDriverError> {
        Ok(self
            .session
            .query("*IDN?", self.timeout)?
            .trim()
            .to_string())
    }

    /// Configures transducer, 4-wire sense, PID gains, and hardware protection limits.
    /// Does NOT turn output on until [`Self::set_output`] is explicitly invoked.
    pub fn initialize(&mut self) -> Result<(), ThermalDriverError> {
        self.config.limits.validate()?;
        self.session.write(
            &format!(":SOUR:FUNC:MODE {}", self.config.control_mode.scpi_token()),
            self.timeout,
        )?;
        self.session.write(
            &format!(":OUTP:SMOD {}", self.config.output_off_mode.scpi_token()),
            self.timeout,
        )?;
        self.session.write(
            &format!(":SENS:TEMP:NPLC {:.3}", self.config.nplc.clamp(0.01, 10.0)),
            self.timeout,
        )?;
        self.session.write(
            if self.config.auto_zero {
                ":SYST:AZER:STAT ON"
            } else {
                ":SYST:AZER:STAT OFF"
            },
            self.timeout,
        )?;
        self.session.write(
            if self.config.line_sync {
                ":SYST:LSYN:STAT ON"
            } else {
                ":SYST:LSYN:STAT OFF"
            },
            self.timeout,
        )?;
        self.session.write(
            if self.config.open_lead_detect {
                ":SENS:TEMP:OPEN:STAT ON"
            } else {
                ":SENS:TEMP:OPEN:STAT OFF"
            },
            self.timeout,
        )?;
        if self.config.cable_resistance_ohms > 0.0 {
            self.session.write(
                &format!(
                    ":SOUR:TEMP:CABL:RES {:.4}",
                    self.config.cable_resistance_ohms.clamp(0.0, 10.0)
                ),
                self.timeout,
            )?;
        }
        if self.config.filter_enabled {
            self.session.write(
                &format!(":SENS:AVER:COUN {}", self.config.filter_count.clamp(1, 100)),
                self.timeout,
            )?;
            self.session.write(":SENS:AVER:STAT ON", self.timeout)?;
        } else {
            self.session.write(":SENS:AVER:STAT OFF", self.timeout)?;
        }
        match self.config.transducer {
            Keithley2510Transducer::Rtd {
                range_ohms,
                current_a,
                alpha,
                beta,
                delta,
                four_wire,
            } => {
                self.session.write(":SENS:TEMP:TRAN RTD", self.timeout)?;
                self.session
                    .write(&format!(":SENS:TEMP:RTD:ALPH {alpha:.6}"), self.timeout)?;
                self.session
                    .write(&format!(":SENS:TEMP:RTD:BETA {beta:.6}"), self.timeout)?;
                self.session
                    .write(&format!(":SENS:TEMP:RTD:DELT {delta:.6}"), self.timeout)?;
                self.session.write(
                    &format!(":SENS:TEMP:RTD:RANG {range_ohms:.3}"),
                    self.timeout,
                )?;
                self.session
                    .write(&format!(":SENS:TEMP:CURR {current_a:.6e}"), self.timeout)?;
                self.session.write(
                    if four_wire {
                        ":SYST:RSEN ON"
                    } else {
                        ":SYST:RSEN OFF"
                    },
                    self.timeout,
                )?;
            }
            Keithley2510Transducer::Thermistor {
                range_ohms,
                current_a,
                steinhart_a,
                steinhart_b,
                steinhart_c,
                four_wire,
            } => {
                self.session.write(":SENS:TEMP:TRAN THER", self.timeout)?;
                self.session
                    .write(&format!(":SENS:TEMP:CURR {current_a:.6e}"), self.timeout)?;
                self.session.write(
                    &format!(":SENS:TEMP:THER:RANG {range_ohms:.3}"),
                    self.timeout,
                )?;
                self.session.write(
                    &format!(":SENS:TEMP:THER:A {steinhart_a:.6e}"),
                    self.timeout,
                )?;
                self.session.write(
                    &format!(":SENS:TEMP:THER:B {steinhart_b:.6e}"),
                    self.timeout,
                )?;
                self.session.write(
                    &format!(":SENS:TEMP:THER:C {steinhart_c:.6e}"),
                    self.timeout,
                )?;
                self.session.write(
                    if four_wire {
                        ":SYST:RSEN ON"
                    } else {
                        ":SYST:RSEN OFF"
                    },
                    self.timeout,
                )?;
            }
        }
        self.apply_pid(self.config.pid)?;
        self.apply_limits(self.config.limits)?;
        Ok(())
    }

    pub fn apply_pid(&mut self, pid: TecPidParams) -> Result<(), ThermalDriverError> {
        self.session
            .write(&format!(":SOUR:TEMP:LCON:GAIN {:.4}", pid.kp), self.timeout)?;
        self.session
            .write(&format!(":SOUR:TEMP:LCON:INT {:.5}", pid.ki), self.timeout)?;
        self.session
            .write(&format!(":SOUR:TEMP:LCON:DER {:.5}", pid.kd), self.timeout)?;
        self.config.pid = pid;
        Ok(())
    }

    pub fn apply_limits(&mut self, limits: TecSafetyLimits) -> Result<(), ThermalDriverError> {
        limits.validate()?;
        self.session.write(
            &format!(":SOUR:VOLT:PROT {:.3}", limits.volt_limit_v),
            self.timeout,
        )?;
        self.session.write(
            &format!(":SENS:CURR:PROT {:.3}", limits.curr_limit_a),
            self.timeout,
        )?;
        self.session.write(
            &format!(":SOUR:TEMP:PROT:HIGH {:.3}", limits.temp_high_c),
            self.timeout,
        )?;
        self.session.write(
            &format!(":SOUR:TEMP:PROT:LOW {:.3}", limits.temp_low_c),
            self.timeout,
        )?;
        self.session
            .write(":SOUR:TEMP:PROT:STAT ON", self.timeout)?;
        self.config.limits = limits;
        Ok(())
    }

    /// Programs a software-computed setpoint directly (`:SOUR:TEMP <T>`) after verifying safety limits.
    pub fn set_temperature(&mut self, target_c: f64) -> Result<(), ThermalDriverError> {
        self.config.limits.validate_setpoint(target_c)?;
        self.session
            .write(&format!(":SOUR:TEMP {target_c:.4}"), self.timeout)?;
        Ok(())
    }

    pub fn set_output(&mut self, enabled: bool) -> Result<(), ThermalDriverError> {
        if enabled {
            self.config.limits.validate()?;
            self.session.write(":OUTP ON", self.timeout)?;
        } else {
            self.session.write(":OUTP OFF", self.timeout)?;
        }
        Ok(())
    }

    pub fn read_telemetry(
        &mut self,
        setpoint_c: f64,
    ) -> Result<TecLiveReading, ThermalDriverError> {
        let raw_i = self.session.query(":MEAS:CURR?", self.timeout)?;
        let tec_current_a = parse_scpi_float("Keithley 2510 (:MEAS:CURR?)", &raw_i)?;
        let raw_t = self.session.query(":MEAS:TEMP?", self.timeout)?;
        let process_temp_c = parse_scpi_float("Keithley 2510 (:MEAS:TEMP?)", &raw_t)?;
        let tec_voltage_v = self
            .session
            .query(":MEAS:VOLT?", self.timeout)
            .ok()
            .and_then(|s| parse_scpi_float("Keithley 2510 (:MEAS:VOLT?)", &s).ok());
        Ok(TecLiveReading {
            setpoint_c,
            process_temp_c,
            tec_current_a,
            tec_voltage_v,
            output_enabled: true,
        })
    }

    /// Reads the live transducer, PID, and protection-limit configuration back from a connected
    /// Keithley 2510 / 2510-AT without modifying any instrument state.
    pub fn read_config_from_instrument(
        &mut self,
    ) -> Result<Keithley2510Config, ThermalDriverError> {
        let mut out = self.config.clone();
        let tran = self
            .session
            .query(":SENS:TEMP:TRAN?", self.timeout)?
            .trim()
            .to_ascii_uppercase();
        let curr_a = self
            .session
            .query(":SENS:TEMP:CURR?", self.timeout)
            .ok()
            .and_then(|s| parse_scpi_float("K2510 CURR", &s).ok())
            .map(|a| Keithley2510Excitation::nearest(a).amps())
            .unwrap_or(8.333e-4);
        let rsen = self
            .session
            .query(":SYST:RSEN?", self.timeout)
            .map(|s| {
                let t = s.trim().to_ascii_uppercase();
                t == "1" || t == "ON"
            })
            .unwrap_or(true);

        if tran.starts_with("THER") {
            let range_ohms = self
                .session
                .query(":SENS:TEMP:THER:RANG?", self.timeout)
                .ok()
                .and_then(|s| parse_scpi_float("K2510 THER RANG", &s).ok())
                .map(|r| Keithley2510ResistanceRange::nearest(r).ohms())
                .unwrap_or(10_000.0);
            let a = self
                .session
                .query(":SENS:TEMP:THER:A?", self.timeout)
                .ok()
                .and_then(|s| parse_scpi_float("K2510 THER A", &s).ok())
                .unwrap_or(1.032e-3);
            let b = self
                .session
                .query(":SENS:TEMP:THER:B?", self.timeout)
                .ok()
                .and_then(|s| parse_scpi_float("K2510 THER B", &s).ok())
                .unwrap_or(2.387e-4);
            let c = self
                .session
                .query(":SENS:TEMP:THER:C?", self.timeout)
                .ok()
                .and_then(|s| parse_scpi_float("K2510 THER C", &s).ok())
                .unwrap_or(1.580e-7);
            out.transducer = Keithley2510Transducer::Thermistor {
                range_ohms,
                current_a: curr_a,
                steinhart_a: a,
                steinhart_b: b,
                steinhart_c: c,
                four_wire: rsen,
            };
        } else {
            let range_ohms = self
                .session
                .query(":SENS:TEMP:RTD:RANG?", self.timeout)
                .ok()
                .and_then(|s| parse_scpi_float("K2510 RTD RANG", &s).ok())
                .map(|r| Keithley2510ResistanceRange::nearest(r).ohms())
                .unwrap_or(1000.0);
            let alpha = self
                .session
                .query(":SENS:TEMP:RTD:ALPH?", self.timeout)
                .ok()
                .and_then(|s| parse_scpi_float("K2510 RTD ALPH", &s).ok())
                .unwrap_or(0.00385);
            let beta = self
                .session
                .query(":SENS:TEMP:RTD:BETA?", self.timeout)
                .ok()
                .and_then(|s| parse_scpi_float("K2510 RTD BETA", &s).ok())
                .unwrap_or(0.10863);
            let delta = self
                .session
                .query(":SENS:TEMP:RTD:DELT?", self.timeout)
                .ok()
                .and_then(|s| parse_scpi_float("K2510 RTD DELT", &s).ok())
                .unwrap_or(1.49999);
            out.transducer = Keithley2510Transducer::Rtd {
                range_ohms,
                current_a: curr_a,
                alpha,
                beta,
                delta,
                four_wire: rsen,
            };
        }

        if let Ok(s) = self.session.query(":SOUR:TEMP:LCON:GAIN?", self.timeout) {
            if let Ok(v) = parse_scpi_float("K2510 KP", &s) {
                out.pid.kp = v;
            }
        }
        if let Ok(s) = self.session.query(":SOUR:TEMP:LCON:INT?", self.timeout) {
            if let Ok(v) = parse_scpi_float("K2510 KI", &s) {
                out.pid.ki = v;
            }
        }
        if let Ok(s) = self.session.query(":SOUR:TEMP:LCON:DER?", self.timeout) {
            if let Ok(v) = parse_scpi_float("K2510 KD", &s) {
                out.pid.kd = v;
            }
        }
        if let Ok(s) = self.session.query(":SOUR:VOLT:PROT?", self.timeout) {
            if let Ok(v) = parse_scpi_float("K2510 VPROT", &s) {
                out.limits.volt_limit_v = v;
            }
        }
        if let Ok(s) = self.session.query(":SENS:CURR:PROT?", self.timeout) {
            if let Ok(v) = parse_scpi_float("K2510 IPROT", &s) {
                out.limits.curr_limit_a = v;
            }
        }
        if let Ok(s) = self.session.query(":SOUR:TEMP:PROT:LOW?", self.timeout) {
            if let Ok(v) = parse_scpi_float("K2510 TLO", &s) {
                out.limits.temp_low_c = v;
            }
        }
        if let Ok(s) = self.session.query(":SOUR:TEMP:PROT:HIGH?", self.timeout) {
            if let Ok(v) = parse_scpi_float("K2510 THI", &s) {
                out.limits.temp_high_c = v;
            }
        }
        Ok(out)
    }
}

/// Sensor type selector for the Arroyo 5300 Series TECSource (`TEC:SENSOR <1..4>`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Arroyo5300SensorType {
    /// Thermistor (`TEC:SENSOR 1`)
    #[default]
    Thermistor,
    /// LM335 IC sensor (`TEC:SENSOR 2`)
    Lm335,
    /// AD590 IC sensor (`TEC:SENSOR 3`)
    Ad590,
    /// Platinum RTD (`TEC:SENSOR 4`)
    Rtd,
}

impl Arroyo5300SensorType {
    pub const ALL: [Self; 4] = [Self::Thermistor, Self::Lm335, Self::Ad590, Self::Rtd];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Thermistor => "Thermistor (NTC)",
            Self::Lm335 => "LM335 IC Sensor",
            Self::Ad590 => "AD590 IC Sensor",
            Self::Rtd => "Platinum RTD",
        }
    }

    pub const fn scpi_code(self) -> u8 {
        match self {
            Self::Thermistor => 1,
            Self::Lm335 => 2,
            Self::Ad590 => 3,
            Self::Rtd => 4,
        }
    }
}

/// Documented control mode for Arroyo 5300 Series (`TEC:MODE:T`, `TEC:MODE:R`, `TEC:MODE:ITE`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Arroyo5300ControlMode {
    #[default]
    Temperature,
    Resistance,
    CurrentIte,
}

impl Arroyo5300ControlMode {
    pub const ALL: [Self; 3] = [Self::Temperature, Self::Resistance, Self::CurrentIte];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Temperature => "Temperature (T)",
            Self::Resistance => "Resistance (R)",
            Self::CurrentIte => "Constant Current (ITE)",
        }
    }

    pub const fn scpi_cmd(self) -> &'static str {
        match self {
            Self::Temperature => "TEC:MODE:T",
            Self::Resistance => "TEC:MODE:R",
            Self::CurrentIte => "TEC:MODE:ITE",
        }
    }
}

/// Documented heat/cool output polarity mode for Arroyo 5300 Series (`TEC:HEATCOOL`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Arroyo5300HeatCoolMode {
    #[default]
    Both,
    HeatOnly,
    CoolOnly,
}

impl Arroyo5300HeatCoolMode {
    pub const ALL: [Self; 3] = [Self::Both, Self::HeatOnly, Self::CoolOnly];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Both => "Bi-Directional (Heat & Cool)",
            Self::HeatOnly => "Heat Only",
            Self::CoolOnly => "Cool Only",
        }
    }

    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Both => "BOTH",
            Self::HeatOnly => "HEAT",
            Self::CoolOnly => "COOL",
        }
    }
}

/// Documented fan control mode for Arroyo 5300 Series (`TEC:FAN`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Arroyo5300FanMode {
    #[default]
    Auto,
    On,
    Off,
}

impl Arroyo5300FanMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::On, Self::Off];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::On => "Always On",
            Self::Off => "Off",
        }
    }
}

/// Configuration for the Arroyo 5300 Series (5305 / 5310) TECSource driver.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Arroyo5300Config {
    pub sensor: Arroyo5300SensorType,
    pub pid: TecPidParams,
    pub limits: TecSafetyLimits,
    /// Control mode (`T`, `R`, `ITE`).
    #[serde(default)]
    pub control_mode: Arroyo5300ControlMode,
    /// Bi-directional heat/cool polarity mode (`BOTH`, `HEAT`, `COOL`).
    #[serde(default)]
    pub heat_cool_mode: Arroyo5300HeatCoolMode,
    /// Fan mode (`AUTO`, `ON`, `OFF`) and manual fan speed percentage (`1..=100`).
    #[serde(default)]
    pub fan_mode: Arroyo5300FanMode,
    #[serde(default = "default_arroyo_fan_pct")]
    pub fan_speed_pct: u8,
    /// Settling tolerance window (±°C) and dwell time (s) (`TEC:TOLERANCE`).
    #[serde(default = "default_arroyo_tol_c")]
    pub tolerance_c: f64,
    #[serde(default = "default_arroyo_tol_s")]
    pub tolerance_time_s: f64,
    /// Sensor excitation current in microamps (`10.0`, `100.0`, or `1000.0` µA on Arroyo 5300).
    #[serde(default = "default_arroyo_sensor_ua")]
    pub sensor_current_ua: f64,
    /// Steinhart-Hart / RTD calibration coefficients (`TEC:CONST a,b,c`).
    #[serde(default = "default_sh_a")]
    pub cal_a: f64,
    #[serde(default = "default_sh_b")]
    pub cal_b: f64,
    #[serde(default = "default_sh_c")]
    pub cal_c: f64,
    /// Optional linear offset (°C) and gain (`1.0`).
    #[serde(default)]
    pub cal_offset_c: f64,
    #[serde(default = "default_one")]
    pub cal_gain: f64,
    /// Sensor resistance / voltage protection limits.
    #[serde(default = "default_sensor_min_ohm")]
    pub sensor_min_limit: f64,
    #[serde(default = "default_sensor_max_ohm")]
    pub sensor_max_limit: f64,
}

fn default_arroyo_fan_pct() -> u8 {
    75
}
fn default_arroyo_tol_c() -> f64 {
    0.05
}
fn default_arroyo_tol_s() -> f64 {
    5.0
}

fn default_arroyo_sensor_ua() -> f64 {
    100.0
}
fn default_sh_a() -> f64 {
    1.129241e-3
}
fn default_sh_b() -> f64 {
    2.341077e-4
}
fn default_sh_c() -> f64 {
    8.775468e-8
}

impl Default for Arroyo5300Config {
    fn default() -> Self {
        Self {
            sensor: Arroyo5300SensorType::Thermistor,
            pid: TecPidParams {
                kp: 1.5,
                ki: 0.1,
                kd: 0.0,
            },
            limits: TecSafetyLimits::default(),
            control_mode: Arroyo5300ControlMode::Temperature,
            heat_cool_mode: Arroyo5300HeatCoolMode::Both,
            fan_mode: Arroyo5300FanMode::Auto,
            fan_speed_pct: 75,
            tolerance_c: 0.05,
            tolerance_time_s: 5.0,
            sensor_current_ua: 100.0,
            cal_a: default_sh_a(),
            cal_b: default_sh_b(),
            cal_c: default_sh_c(),
            cal_offset_c: 0.0,
            cal_gain: 1.0,
            sensor_min_limit: 10.0,
            sensor_max_limit: 100_000.0,
        }
    }
}

/// Typed SCPI driver for the **Arroyo 5300 Series (5305 / 5310) TECSource** controller.
pub struct Arroyo5300Driver<'a> {
    session: &'a mut dyn GpibSession,
    config: Arroyo5300Config,
    timeout: Duration,
}

impl<'a> Arroyo5300Driver<'a> {
    pub fn new(session: &'a mut dyn GpibSession, config: Arroyo5300Config) -> Self {
        Self {
            session,
            config,
            timeout: THERMAL_IO_TIMEOUT,
        }
    }

    pub fn identify(&mut self) -> Result<String, ThermalDriverError> {
        Ok(self
            .session
            .query("*IDN?", self.timeout)?
            .trim()
            .to_string())
    }

    pub fn initialize(&mut self) -> Result<(), ThermalDriverError> {
        self.config.limits.validate()?;
        self.session
            .write(self.config.control_mode.scpi_cmd(), self.timeout)?;
        self.session.write(
            &format!("TEC:HEATCOOL {}", self.config.heat_cool_mode.scpi_token()),
            self.timeout,
        )?;
        match self.config.fan_mode {
            Arroyo5300FanMode::Auto => self.session.write("TEC:FAN AUTO", self.timeout)?,
            Arroyo5300FanMode::Off => self.session.write("TEC:FAN OFF", self.timeout)?,
            Arroyo5300FanMode::On => self.session.write(
                &format!("TEC:FAN {}", self.config.fan_speed_pct.clamp(1, 100)),
                self.timeout,
            )?,
        }
        self.session.write(
            &format!(
                "TEC:TOLERANCE {:.3},{:.1}",
                self.config.tolerance_c.clamp(0.001, 10.0),
                self.config.tolerance_time_s.clamp(0.1, 3600.0)
            ),
            self.timeout,
        )?;
        self.session.write(
            &format!("TEC:SENSOR {}", self.config.sensor.scpi_code()),
            self.timeout,
        )?;
        // Per Arroyo 5300 manual, thermistor excitation current is discrete: 10 uA or 100 uA.
        if self.config.sensor == Arroyo5300SensorType::Thermistor {
            let discrete_ua = if self.config.sensor_current_ua <= 50.0 {
                10
            } else {
                100
            };
            self.session
                .write(&format!("TEC:SENSOR:CURR {discrete_ua}"), self.timeout)?;
        }
        if self.config.cal_a.is_finite()
            && self.config.cal_b.is_finite()
            && self.config.cal_c.is_finite()
        {
            self.session.write(
                &format!(
                    "TEC:CONST {:.6e},{:.6e},{:.6e}",
                    self.config.cal_a, self.config.cal_b, self.config.cal_c
                ),
                self.timeout,
            )?;
        }
        self.apply_pid(self.config.pid)?;
        self.apply_limits(self.config.limits)?;
        Ok(())
    }

    /// Reads the live sensor type, Steinhart-Hart constants, PID gains, and safety limits back
    /// from a connected Arroyo 5300 Series controller without modifying instrument state.
    pub fn read_config_from_instrument(&mut self) -> Result<Arroyo5300Config, ThermalDriverError> {
        let mut out = self.config.clone();
        if let Ok(s) = self.session.query("TEC:SENSOR?", self.timeout) {
            if let Ok(code) = parse_scpi_float("Arroyo SENSOR", &s) {
                out.sensor = match code.round() as u8 {
                    2 => Arroyo5300SensorType::Lm335,
                    3 => Arroyo5300SensorType::Ad590,
                    4 => Arroyo5300SensorType::Rtd,
                    _ => Arroyo5300SensorType::Thermistor,
                };
            }
        }
        if let Ok(s) = self.session.query("TEC:CONST?", self.timeout) {
            let parts: Vec<f64> = s
                .split(',')
                .filter_map(|p| p.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .collect();
            if parts.len() >= 3 {
                out.cal_a = parts[0];
                out.cal_b = parts[1];
                out.cal_c = parts[2];
            }
        }
        if let Ok(s) = self.session.query("TEC:PID?", self.timeout) {
            let parts: Vec<f64> = s
                .split(',')
                .filter_map(|p| p.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .collect();
            if parts.len() >= 3 {
                out.pid.kp = parts[0];
                out.pid.ki = parts[1];
                out.pid.kd = parts[2];
            }
        }
        if let Ok(s) = self.session.query("TEC:LIM:THI?", self.timeout) {
            if let Ok(v) = parse_scpi_float("Arroyo THI", &s) {
                out.limits.temp_high_c = v;
            }
        }
        if let Ok(s) = self.session.query("TEC:LIM:TLO?", self.timeout) {
            if let Ok(v) = parse_scpi_float("Arroyo TLO", &s) {
                out.limits.temp_low_c = v;
            }
        }
        if let Ok(s) = self.session.query("TEC:LIM:ITE?", self.timeout) {
            if let Ok(v) = parse_scpi_float("Arroyo ITE", &s) {
                out.limits.curr_limit_a = v;
            }
        }
        if let Ok(s) = self.session.query("TEC:LIM:V?", self.timeout) {
            if let Ok(v) = parse_scpi_float("Arroyo V", &s) {
                out.limits.volt_limit_v = v;
            }
        }
        Ok(out)
    }

    pub fn apply_pid(&mut self, pid: TecPidParams) -> Result<(), ThermalDriverError> {
        self.session.write(
            &format!("TEC:PID {:.4},{:.5},{:.5}", pid.kp, pid.ki, pid.kd),
            self.timeout,
        )?;
        self.config.pid = pid;
        Ok(())
    }

    pub fn apply_limits(&mut self, limits: TecSafetyLimits) -> Result<(), ThermalDriverError> {
        limits.validate()?;
        self.session.write(
            &format!("TEC:LIM:THI {:.3}", limits.temp_high_c),
            self.timeout,
        )?;
        self.session.write(
            &format!("TEC:LIM:TLO {:.3}", limits.temp_low_c),
            self.timeout,
        )?;
        self.session.write(
            &format!("TEC:LIM:ITE {:.3}", limits.curr_limit_a),
            self.timeout,
        )?;
        self.session.write(
            &format!("TEC:LIM:V {:.3}", limits.volt_limit_v),
            self.timeout,
        )?;
        self.config.limits = limits;
        Ok(())
    }

    /// Programs a software-computed setpoint directly (`TEC:T <T>`) after verifying safety limits.
    pub fn set_temperature(&mut self, target_c: f64) -> Result<(), ThermalDriverError> {
        self.config.limits.validate_setpoint(target_c)?;
        self.session
            .write(&format!("TEC:T {target_c:.4}"), self.timeout)?;
        Ok(())
    }

    pub fn set_output(&mut self, enabled: bool) -> Result<(), ThermalDriverError> {
        if enabled {
            self.config.limits.validate()?;
            self.session.write("TEC:OUT 1", self.timeout)?;
        } else {
            self.session.write("TEC:OUT 0", self.timeout)?;
        }
        Ok(())
    }

    pub fn read_telemetry(
        &mut self,
        setpoint_c: f64,
    ) -> Result<TecLiveReading, ThermalDriverError> {
        let raw_t = self.session.query("TEC:T?", self.timeout)?;
        let process_temp_c = parse_scpi_float("Arroyo 5300 (TEC:T?)", &raw_t)?;
        let raw_i = self.session.query("TEC:ITE?", self.timeout)?;
        let tec_current_a = parse_scpi_float("Arroyo 5300 (TEC:ITE?)", &raw_i)?;
        let tec_voltage_v = self
            .session
            .query("TEC:V?", self.timeout)
            .ok()
            .and_then(|s| parse_scpi_float("Arroyo 5300 (TEC:V?)", &s).ok());
        Ok(TecLiveReading {
            setpoint_c,
            process_temp_c,
            tec_current_a,
            tec_voltage_v,
            output_enabled: true,
        })
    }
}

/// Sensor probe type for a reference thermometer channel (e.g., Fluke / Hart 1529 Chub-E4).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThermometerSensorType {
    #[default]
    PrtRtd,
    SprtIts90,
    ThermistorNtc,
    Thermocouple,
}

impl ThermometerSensorType {
    pub const ALL: [Self; 4] = [
        Self::PrtRtd,
        Self::SprtIts90,
        Self::ThermistorNtc,
        Self::Thermocouple,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::PrtRtd => "PRT / RTD (PT100/PT1000)",
            Self::SprtIts90 => "SPRT (ITS-90)",
            Self::ThermistorNtc => "Thermistor (NTC)",
            Self::Thermocouple => "Thermocouple (K/J/T/S)",
        }
    }
}

/// Calibration polynomial model for a reference thermometer channel.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThermometerCalModel {
    #[default]
    Its90,
    CallendarVanDusen,
    SteinhartHart,
    LinearOffsetGain,
}

impl ThermometerCalModel {
    pub const ALL: [Self; 4] = [
        Self::Its90,
        Self::CallendarVanDusen,
        Self::SteinhartHart,
        Self::LinearOffsetGain,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Its90 => "ITS-90 (Rtpw, a4/b4)",
            Self::CallendarVanDusen => "Callendar-Van Dusen (R0, α, β, δ)",
            Self::SteinhartHart => "Steinhart-Hart (A, B, C)",
            Self::LinearOffsetGain => "Linear (Offset + Gain)",
        }
    }
}

/// Per-channel sensor, excitation, calibration coefficients, and limits for a reference thermometer
/// (Fluke 1529 Chub-E4 channels 1..=4).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThermometerChannelConfig {
    pub channel: u8,
    pub enabled: bool,
    pub label: String,
    pub sensor_type: ThermometerSensorType,
    /// Sensor excitation current in mA (e.g. `1.0` mA for PT100, `0.1` mA for PT1000/thermistor).
    pub sensor_current_ma: f64,
    pub cal_model: ThermometerCalModel,
    /// Nominal ice-point resistance R0 / Rtpw (Ohms).
    pub r0_ohms: f64,
    /// Calibration coefficients (α/A/a4, β/B/b4, δ/C/c4, offset °C, gain).
    pub coeff_a: f64,
    pub coeff_b: f64,
    pub coeff_c: f64,
    pub offset_c: f64,
    pub gain: f64,
    /// Per-channel temperature alarm/validity limits (°C).
    pub low_limit_c: f64,
    pub high_limit_c: f64,
}

impl ThermometerChannelConfig {
    pub fn default_for_channel(ch: u8) -> Self {
        let (enabled, label) = match ch {
            1 => (true, "DUT Block PRT".to_string()),
            2 => (true, "Chamber Air PRT".to_string()),
            3 => (false, "Heatsink PRT".to_string()),
            _ => (false, "Lab Reference PRT".to_string()),
        };
        Self {
            channel: ch.clamp(1, 4),
            enabled,
            label,
            sensor_type: ThermometerSensorType::PrtRtd,
            sensor_current_ma: 1.0,
            cal_model: ThermometerCalModel::Its90,
            r0_ohms: 100.0,
            coeff_a: 3.9083e-3,
            coeff_b: -5.775e-7,
            coeff_c: 0.0,
            offset_c: 0.0,
            gain: 1.0,
            low_limit_c: -50.0,
            high_limit_c: 150.0,
        }
    }

    pub fn default_four_channels() -> [Self; 4] {
        [
            Self::default_for_channel(1),
            Self::default_for_channel(2),
            Self::default_for_channel(3),
            Self::default_for_channel(4),
        ]
    }

    /// Applies user offset/gain calibration to a raw channel reading (°C).
    pub fn apply_user_cal(&self, raw_c: f64) -> f64 {
        raw_c * self.gain + self.offset_c
    }

    /// Checks whether a temperature reading falls within the channel's configured limits.
    pub fn within_limits(&self, temp_c: f64) -> bool {
        temp_c.is_finite() && temp_c >= self.low_limit_c && temp_c <= self.high_limit_c
    }
}

/// Multi-channel temperature reading from a **Fluke / Hart Scientific 1529 Chub-E4** thermometer.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct Fluke1529Reading {
    pub ch1_c: Option<f64>,
    pub ch2_c: Option<f64>,
    pub ch3_c: Option<f64>,
    pub ch4_c: Option<f64>,
}

impl Fluke1529Reading {
    pub fn channel(&self, ch: u8) -> Option<f64> {
        match ch {
            1 => self.ch1_c,
            2 => self.ch2_c,
            3 => self.ch3_c,
            4 => self.ch4_c,
            _ => None,
        }
    }
}

/// Manual-verified sampling & filtering parameters for the Fluke / Hart 1529 Chub-E4.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Fluke1529SamplingConfig {
    /// Temperature readout unit (`C`, `F`, or `K`; default `C`).
    pub unit: char,
    /// Enable digital moving-average filter (`SENS:AVER:STAT ON|OFF`).
    pub filter_enabled: bool,
    /// Filter averaging window count (`1..=100`).
    pub filter_count: u8,
    /// Explicit opt-in guard: must be `true` before PPA writes probe calibration coefficients
    /// to Fluke 1529 non-volatile probe tables (defaults to `false` to protect lab calibrations).
    #[serde(default)]
    pub allow_write_probe_table: bool,
}

impl Default for Fluke1529SamplingConfig {
    fn default() -> Self {
        Self {
            unit: 'C',
            filter_enabled: false,
            filter_count: 10,
            allow_write_probe_table: false,
        }
    }
}

/// Typed SCPI driver for the **Fluke / Hart Scientific 1529 Chub-E4 Standards Thermometer**.
pub struct Fluke1529Driver<'a> {
    session: &'a mut dyn GpibSession,
    timeout: Duration,
}

impl<'a> Fluke1529Driver<'a> {
    pub fn new(session: &'a mut dyn GpibSession) -> Self {
        Self {
            session,
            timeout: THERMAL_IO_TIMEOUT,
        }
    }

    pub fn identify(&mut self) -> Result<String, ThermalDriverError> {
        Ok(self
            .session
            .query("*IDN?", self.timeout)?
            .trim()
            .to_string())
    }

    /// Programs temperature unit and sampling/filtering settings on the Fluke 1529.
    pub fn apply_sampling_config(
        &mut self,
        cfg: &Fluke1529SamplingConfig,
    ) -> Result<(), ThermalDriverError> {
        let unit = match cfg.unit.to_ascii_uppercase() {
            'F' => 'F',
            'K' => 'K',
            _ => 'C',
        };
        self.session
            .write(&format!("UNIT:TEMP {unit}"), self.timeout)?;
        let count = cfg.filter_count.clamp(1, 100);
        self.session
            .write(&format!("SENS:AVER:COUN {count}"), self.timeout)?;
        self.session.write(
            if cfg.filter_enabled {
                "SENS:AVER:STAT ON"
            } else {
                "SENS:AVER:STAT OFF"
            },
            self.timeout,
        )?;
        Ok(())
    }

    /// Reads sampling/filtering configuration and active channel probe metadata from the Fluke 1529.
    pub fn read_sampling_config_from_instrument(
        &mut self,
    ) -> Result<Fluke1529SamplingConfig, ThermalDriverError> {
        let mut out = Fluke1529SamplingConfig::default();
        if let Ok(u) = self.session.query("UNIT:TEMP?", self.timeout) {
            if let Some(ch) = u.trim().chars().next() {
                out.unit = ch.to_ascii_uppercase();
            }
        }
        if let Ok(s) = self.session.query("SENS:AVER:STAT?", self.timeout) {
            let t = s.trim().to_ascii_uppercase();
            out.filter_enabled = t == "1" || t == "ON";
        }
        if let Ok(s) = self.session.query("SENS:AVER:COUN?", self.timeout) {
            if let Ok(v) = parse_scpi_float("Fluke 1529 AVER COUN", &s) {
                out.filter_count = (v.round() as i64).clamp(1, 100) as u8;
            }
        }
        Ok(out)
    }

    /// Reads a single channel `1..=4` via `READ? <ch>` (in °C).
    pub fn read_channel(&mut self, channel: u8) -> Result<f64, ThermalDriverError> {
        if !(1..=4).contains(&channel) {
            return Err(ThermalDriverError::InvalidChannel(channel));
        }
        let raw = self
            .session
            .query(&format!("READ? {channel}"), self.timeout)?;
        parse_scpi_float(&format!("Fluke 1529 (READ? {channel})"), &raw)
    }

    /// Reads all enabled channels (`enabled_mask[0]` = Ch 1 .. `enabled_mask[3]` = Ch 4).
    pub fn read_enabled_channels(
        &mut self,
        enabled_mask: [bool; 4],
    ) -> Result<Fluke1529Reading, ThermalDriverError> {
        let mut out = Fluke1529Reading::default();
        if enabled_mask[0] {
            out.ch1_c = Some(self.read_channel(1)?);
        }
        if enabled_mask[1] {
            out.ch2_c = Some(self.read_channel(2)?);
        }
        if enabled_mask[2] {
            out.ch3_c = Some(self.read_channel(3)?);
        }
        if enabled_mask[3] {
            out.ch4_c = Some(self.read_channel(4)?);
        }
        Ok(out)
    }
}

/// Deterministic simulated thermal chamber + Fluke 1529 + Ambient THP + DUT model
/// for offline Pandora-PPA testing and CI verification.
#[derive(Debug, Clone)]
pub struct SimThermalChamber {
    pub controller: TecControllerKind,
    pub pv_temp_c: f64,
    pub dut_temp_c: f64,
    pub ambient_temp_c: f64,
    pub ambient_rh_pct: f64,
    pub ambient_press_hpa: f64,
    /// First-order thermal time constant of the chamber airbath (seconds).
    pub chamber_tau_s: f64,
    /// Thermal lag time constant between chamber air and DUT core (seconds).
    pub dut_tau_s: f64,
    /// Simulated DUT nominal value at `ref_temp_c` (e.g. `10.0` V or `10_000.0` Ohm).
    pub dut_nominal: f64,
    /// Simulated linear TC `alpha` in `ppm/°C` at `ref_temp_c`.
    pub dut_alpha_ppm_per_c: f64,
    /// Simulated quadratic TC `beta` in `ppm/°C²` around `ref_temp_c`.
    pub dut_beta_ppm_per_c2: f64,
    /// Reference temperature `T_ref` in °C (default `23.0`).
    pub ref_temp_c: f64,
    /// Deterministic linear time drift of DUT in `ppm/hour`.
    pub dut_drift_ppm_per_h: f64,
    step_counter: u64,
}

impl Default for SimThermalChamber {
    fn default() -> Self {
        Self {
            controller: TecControllerKind::Keithley2510,
            pv_temp_c: 23.0,
            dut_temp_c: 23.0,
            ambient_temp_c: 23.0,
            ambient_rh_pct: 42.5,
            ambient_press_hpa: 1013.25,
            chamber_tau_s: 120.0,
            dut_tau_s: 180.0,
            dut_nominal: 10.0,
            dut_alpha_ppm_per_c: -0.45,
            dut_beta_ppm_per_c2: -0.018,
            ref_temp_c: 23.0,
            dut_drift_ppm_per_h: 0.01,
            step_counter: 0,
        }
    }
}

/// Snapshot emitted by [`SimThermalChamber::step`] for one software-computed sweep point.
#[derive(Debug, Clone, Copy)]
pub struct SimThermalSnapshot {
    pub tec: TecLiveReading,
    pub fluke1529: Fluke1529Reading,
    pub ambient_temp_c: f64,
    pub ambient_rh_pct: f64,
    pub ambient_press_hpa: f64,
    pub dut_value: f64,
}

impl SimThermalChamber {
    pub fn new(controller: TecControllerKind, initial_temp_c: f64) -> Self {
        Self {
            controller,
            pv_temp_c: initial_temp_c,
            dut_temp_c: initial_temp_c,
            ..Self::default()
        }
    }

    /// Advances the thermal chamber physics by `dt_s` seconds toward `setpoint_c`.
    pub fn step(&mut self, setpoint_c: f64, dt_s: f64, elapsed_s: f64) -> SimThermalSnapshot {
        self.step_counter = self.step_counter.wrapping_add(1);
        let dt = dt_s.max(0.1);
        let k_ch = 1.0 - (-dt / self.chamber_tau_s.max(1.0)).exp();
        let k_dut = 1.0 - (-dt / self.dut_tau_s.max(1.0)).exp();

        self.pv_temp_c += (setpoint_c - self.pv_temp_c) * k_ch;
        self.dut_temp_c += (self.pv_temp_c - self.dut_temp_c) * k_dut;

        // Deterministic micro-ripple (no RNG dependency)
        let phase = self.step_counter as f64;
        let ripple_c = 0.0012 * (phase * 0.73).sin() + 0.0005 * (phase * 1.91).cos();
        let pv_meas = self.pv_temp_c + ripple_c;

        // Ambient lab drift (~0.15 C diurnal sine)
        let amb_t = self.ambient_temp_c + 0.15 * (elapsed_s / 7200.0).sin();
        let amb_rh = self.ambient_rh_pct + 0.6 * (elapsed_s / 9000.0).cos();
        let amb_p = self.ambient_press_hpa + 0.35 * (elapsed_s / 14400.0).sin();

        // TEC drive current proportional to (SP - PV) + thermal loss to ambient
        let tec_curr = ((setpoint_c - self.pv_temp_c) * 0.65 + (self.pv_temp_c - amb_t) * 0.08)
            .clamp(-3.15, 3.15);
        let tec_volt = tec_curr * 2.4;

        // Fluke 1529 4-channel probe model:
        // Ch1 = DUT block PRT, Ch2 = Airbath air PRT, Ch3 = Heatsink PRT, Ch4 = Lab reference PRT
        let f1529 = Fluke1529Reading {
            ch1_c: Some(self.dut_temp_c + 0.0008 * (phase * 1.13).cos()),
            ch2_c: Some(self.pv_temp_c - 0.04 + 0.0015 * (phase * 0.61).sin()),
            ch3_c: Some(amb_t + 0.35 * tec_curr.abs() + 0.02),
            ch4_c: Some(amb_t + 0.015),
        };

        // DUT quadratic TC + small time drift + sub-0.02 ppm measurement noise
        let dt_ref = self.dut_temp_c - self.ref_temp_c;
        let ppm_tc = self.dut_alpha_ppm_per_c * dt_ref + self.dut_beta_ppm_per_c2 * dt_ref * dt_ref;
        let ppm_drift = self.dut_drift_ppm_per_h * (elapsed_s / 3600.0);
        let ppm_noise = 0.015 * (phase * 2.37).sin();
        let dut_value = self.dut_nominal * (1.0 + (ppm_tc + ppm_drift + ppm_noise) * 1e-6);

        SimThermalSnapshot {
            tec: TecLiveReading {
                setpoint_c,
                process_temp_c: pv_meas,
                tec_current_a: tec_curr,
                tec_voltage_v: Some(tec_volt),
                output_enabled: true,
            },
            fluke1529: f1529,
            ambient_temp_c: amb_t,
            ambient_rh_pct: amb_rh,
            ambient_press_hpa: amb_p,
            dut_value,
        }
    }
}

/// Parses a single floating-point value from a SCPI reply (tolerating trailing units or commas).
pub fn parse_scpi_float(instrument: &str, raw: &str) -> Result<f64, ThermalDriverError> {
    let trimmed = raw.trim();
    let token = trimmed
        .split(|c: char| c == ',' || c.is_whitespace())
        .next()
        .unwrap_or("");
    let cleaned = token.trim_end_matches(|c: char| c.is_alphabetic() || c == '°');
    cleaned
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| ThermalDriverError::ParseError {
            instrument: instrument.to_string(),
            raw: trimmed.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_transport::{check_gate, EndpointConfig, WriteGateMode};
    use std::collections::VecDeque;

    struct MockThermalSession {
        endpoint: EndpointConfig,
        gate: WriteGateMode,
        tx_log: Vec<String>,
        rx_queue: VecDeque<String>,
    }

    impl MockThermalSession {
        fn new(gate: WriteGateMode, replies: &[&str]) -> Self {
            Self {
                endpoint: EndpointConfig::Simulated {
                    profile: "keithley2510".into(),
                    pad: 25,
                },
                gate,
                tx_log: Vec::new(),
                rx_queue: replies.iter().map(|s| (*s).to_string()).collect(),
            }
        }
    }

    impl GpibSession for MockThermalSession {
        fn target_name(&self) -> &str {
            "MOCK_THERMAL"
        }
        fn endpoint(&self) -> &EndpointConfig {
            &self.endpoint
        }
        fn gate_mode(&self) -> WriteGateMode {
            self.gate
        }
        fn set_gate_mode(&mut self, mode: WriteGateMode) {
            self.gate = mode;
        }
        fn is_desync_suspected(&self) -> bool {
            false
        }
        fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
            check_gate(cmd, self.gate)?;
            self.tx_log.push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(&mut self, _timeout: Duration) -> Result<String, TransportError> {
            Ok(self.rx_queue.pop_front().unwrap_or_else(|| "0.0".into()))
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(0)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    #[test]
    fn keithley2510_enforces_safety_limits_and_passes_write_gate() {
        let mut sess = MockThermalSession::new(
            WriteGateMode::SmuCharacterization {
                allow_hv_above_100v: false,
            },
            &["1.25", "24.850", "3.10"],
        );
        let cfg = Keithley2510Config::default();
        let mut drv = Keithley2510Driver::new(&mut sess, cfg);
        drv.initialize().expect("K2510 init should pass gate");
        drv.set_temperature(25.0).expect("valid setpoint");
        assert!(
            drv.set_temperature(95.0).is_err(),
            "above temp_high_c must fail"
        );
        assert!(
            drv.set_temperature(-10.0).is_err(),
            "below temp_low_c must fail"
        );
        drv.set_output(true).expect("output on");
        let r = drv.read_telemetry(25.0).expect("telemetry");
        assert!((r.process_temp_c - 24.85).abs() < 1e-6);
        assert!((r.tec_current_a - 1.25).abs() < 1e-6);
        drv.set_output(false).expect("output off");
    }

    #[test]
    fn arroyo5300_initializes_sets_temp_and_emergency_off_passes_readonly() {
        let mut sess = MockThermalSession::new(
            WriteGateMode::SmuCharacterization {
                allow_hv_above_100v: false,
            },
            &["25.125", "0.840", "2.05"],
        );
        let mut drv = Arroyo5300Driver::new(&mut sess, Arroyo5300Config::default());
        drv.initialize().expect("Arroyo init");
        drv.set_temperature(25.125).expect("valid setpoint");
        assert!(drv.set_temperature(120.0).is_err());
        drv.set_output(true).expect("output on");
        let r = drv.read_telemetry(25.125).expect("telemetry");
        assert!((r.process_temp_c - 25.125).abs() < 1e-6);
        assert!((r.tec_current_a - 0.840).abs() < 1e-6);
        // Emergency off must pass even in ReadOnly
        sess.set_gate_mode(WriteGateMode::ReadOnly);
        let mut drv_ro = Arroyo5300Driver::new(&mut sess, Arroyo5300Config::default());
        drv_ro
            .set_output(false)
            .expect("TEC:OUT 0 allowed in ReadOnly");
    }

    #[test]
    fn fluke1529_reads_selected_channels_in_readonly_mode() {
        let mut sess = MockThermalSession::new(WriteGateMode::ReadOnly, &["23.0145", "22.9871"]);
        let mut drv = Fluke1529Driver::new(&mut sess);
        let reading = drv
            .read_enabled_channels([true, false, true, false])
            .expect("Fluke 1529 multi-channel read");
        assert!((reading.ch1_c.unwrap() - 23.0145).abs() < 1e-6);
        assert!(reading.ch2_c.is_none());
        assert!((reading.ch3_c.unwrap() - 22.9871).abs() < 1e-6);
        assert!(reading.ch4_c.is_none());
        assert!(drv.read_channel(5).is_err());
    }
}
