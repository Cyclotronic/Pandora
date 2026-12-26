//! Source/Measure Unit (SMU) instrument family library for `Pandora - Characterization`
//! (`VI-Tracer` and future semiconductor/component characterization functions).
//!
//! Supported instrument families:
//! - **Keithley 2400** (SourceMeter — SCPI)
//! - **HP / Agilent 4142B** (Modular DC Source/Monitor mainframe + plug-in modules:
//!   `41420A` HPSMU, `41421B` MPSMU, `41422A` HCU, `41423A` HVU, `41424A` VS/VMU, `41425A` AFU, GNDU)
//! - **Keithley 2602** (Dual-Channel System SourceMeter — TSP/Lua)
//! - **Keithley 2635A** (Low-Current System SourceMeter — TSP/Lua, Triax Guard, HV Interlock)
//! - **Keithley 237** (High-Voltage Source-Measure Unit, ±1100 V / ±100 mA — IEEE-488.1 DDC)
//! - **Keysight / Agilent U2722A** (3-Channel USB Modular SMU — SCPI)

pub mod keithley237;
pub mod keithley2450;
pub mod models;
pub mod sim_dut;

pub use keithley2450::{
    Keithley2450CommandSet, Keithley2450Config, Keithley2450FilterType, Keithley2450Model,
    Keithley2450OffMode, Keithley2450Terminals,
};
pub use models::{
    compute_delta_voltage, DeltaDetectorKind, Keithley2400Model, Keithley2400SeriesConfig,
    Keithley2400UnitConfig, Keithley2600Model, Keithley2600NodeConfig, Keithley2600SeriesConfig,
    Keithley6430Option, KeithleyElectrometerModel,
};

use chrono::{DateTime, Utc};
use pandora_transport::{GpibSession, TransportError, WriteGateMode};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Supported SMU, Electrometer, SourceMeter, and External DMM Detector families for Pandora Parametric Analyzer (PPA).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SmuFamily {
    #[default]
    Keithley2400,
    Keithley2450Series,
    #[serde(alias = "keithley2602", alias = "keithley2635a")]
    Keithley2600Series,
    Hp4142B,
    Keithley6430,
    KeithleyElectrometer,
    Keithley236,
    Keithley237,
    Keithley238,
    KeysightU2722A,
    /// Standalone precision DMM / nanovoltmeter acting as a detector or datalogger channel (supports 0-SMU configs).
    ExternalDmm,
}

impl SmuFamily {
    pub const ALL: [Self; 11] = [
        Self::Keithley2400,
        Self::Keithley2450Series,
        Self::Keithley2600Series,
        Self::Hp4142B,
        Self::Keithley6430,
        Self::KeithleyElectrometer,
        Self::Keithley236,
        Self::Keithley237,
        Self::Keithley238,
        Self::KeysightU2722A,
        Self::ExternalDmm,
    ];

    pub const fn is_smu(self) -> bool {
        !matches!(self, Self::ExternalDmm)
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Keithley2400 => "Keithley 2400 Series SourceMeter (Multi-Model / Multi-Unit)",
            Self::Keithley2450Series => {
                "Keithley 2450 / 2460 / 2470 Touch SourceMeter (Native SCPI / TSP)"
            }
            Self::Keithley2600Series => {
                "Keithley 2600 Series System SourceMeter (1-Ch & 2-Ch / TSP-Link)"
            }
            Self::Hp4142B => "HP / Agilent 4142B Modular DC Source/Monitor",
            Self::Keithley6430 => "Keithley 6430 Sub-Femtoamp Remote SourceMeter",
            Self::KeithleyElectrometer => {
                "Keithley Electrometers & Picoammeters (6517 / 6485 / 6487 / 487)"
            }
            Self::Keithley236 => "Keithley 236 Source-Measure Unit (±110 V / ±100 mA)",
            Self::Keithley237 => "Keithley 237 High-Voltage SMU (±1100 V / ±100 mA)",
            Self::Keithley238 => "Keithley 238 High-Current SMU (±110 V / ±1 A)",
            Self::KeysightU2722A => "Keysight / Agilent U2722A 3-Ch USB Modular SMU",
            Self::ExternalDmm => {
                "External Precision DMM / Nanovoltmeter Detector (No SMU Required)"
            }
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Keithley2400 => "Keithley 2400 Series",
            Self::Keithley2450Series => "Keithley 2450/2460/2470",
            Self::Keithley2600Series => "Keithley 2600 Series",
            Self::Hp4142B => "HP 4142B",
            Self::Keithley6430 => "Keithley 6430",
            Self::KeithleyElectrometer => "Keithley 6517/648x/487",
            Self::Keithley236 => "Keithley 236",
            Self::Keithley237 => "Keithley 237",
            Self::Keithley238 => "Keithley 238",
            Self::KeysightU2722A => "Keysight U2722A",
            Self::ExternalDmm => "External DMM Detector",
        }
    }

    pub const fn dialect(self) -> SmuCommandDialect {
        match self {
            Self::Keithley2400
            | Self::Keithley2450Series
            | Self::KeysightU2722A
            | Self::Keithley6430
            | Self::KeithleyElectrometer
            | Self::ExternalDmm => SmuCommandDialect::Scpi,
            Self::Hp4142B => SmuCommandDialect::Hp4142Native,
            Self::Keithley2600Series => SmuCommandDialect::TspLua,
            Self::Keithley236 | Self::Keithley237 | Self::Keithley238 => {
                SmuCommandDialect::Keithley23xDdc
            }
        }
    }

    pub const fn default_gpib_pad(self) -> u8 {
        match self {
            Self::Keithley2400 | Self::Keithley2450Series => 24,
            Self::Keithley2600Series => 26,
            Self::Hp4142B => 17,
            Self::Keithley6430 => 24,
            Self::KeithleyElectrometer => 27,
            Self::Keithley236 | Self::Keithley237 | Self::Keithley238 => 16,
            Self::KeysightU2722A => 1,
            Self::ExternalDmm => 22,
        }
    }

    pub fn default_visa_resource(self) -> &'static str {
        match self {
            Self::Keithley2400 | Self::Keithley2450Series => "GPIB0::24::INSTR",
            Self::Keithley2600Series => "GPIB0::26::INSTR",
            Self::Hp4142B => "GPIB0::17::INSTR",
            Self::Keithley6430 => "GPIB0::24::INSTR",
            Self::KeithleyElectrometer => "GPIB0::27::INSTR",
            Self::Keithley236 | Self::Keithley237 | Self::Keithley238 => "GPIB0::16::INSTR",
            Self::KeysightU2722A => "USB0::0x0957::0x4118::MY00000001::0::INSTR",
            Self::ExternalDmm => "GPIB0::22::INSTR",
        }
    }

    /// Returns co-located offline reference documentation (`operation.md`, `communication.md`, `service.md`).
    pub fn reference_docs(self) -> SmuReferenceDocs {
        match self {
            Self::Keithley2400 | Self::Keithley2450Series => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/keithley2400/operation.md"),
                communication_md: include_str!("docs/keithley2400/communication.md"),
                service_md: include_str!("docs/keithley2400/service.md"),
            },
            Self::Keithley2600Series => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/keithley2602/operation.md"),
                communication_md: include_str!("docs/keithley2602/communication.md"),
                service_md: include_str!("docs/keithley2602/service.md"),
            },
            Self::Hp4142B => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/hp4142b/operation.md"),
                communication_md: include_str!("docs/hp4142b/communication.md"),
                service_md: include_str!("docs/hp4142b/service.md"),
            },
            Self::Keithley6430 => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/keithley6430/operation.md"),
                communication_md: include_str!("docs/keithley6430/communication.md"),
                service_md: include_str!("docs/keithley6430/service.md"),
            },
            Self::KeithleyElectrometer => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/electrometers/operation.md"),
                communication_md: include_str!("docs/electrometers/communication.md"),
                service_md: include_str!("docs/electrometers/service.md"),
            },
            Self::Keithley236 | Self::Keithley237 | Self::Keithley238 => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/keithley237/operation.md"),
                communication_md: include_str!("docs/keithley237/communication.md"),
                service_md: include_str!("docs/keithley237/service.md"),
            },
            Self::KeysightU2722A => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/u2722a/operation.md"),
                communication_md: include_str!("docs/u2722a/communication.md"),
                service_md: include_str!("docs/u2722a/service.md"),
            },
            Self::ExternalDmm => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/keithley2400/operation.md"),
                communication_md: include_str!("docs/keithley2400/communication.md"),
                service_md: include_str!("docs/keithley2400/service.md"),
            },
        }
    }

    /// Default channel specifications for non-modular instruments (or default bench racks).
    pub fn default_channels(self) -> Vec<SmuChannelSpec> {
        match self {
            Self::Keithley2400 => Keithley2400SeriesConfig::default().active_channels(),
            Self::Keithley2450Series => Keithley2450Config::default().active_channels(),
            Self::Keithley2600Series => Keithley2600SeriesConfig::default().active_channels(),
            Self::Hp4142B => Hp4142SlotConfig::default_rack().active_channels(),
            Self::Keithley6430 => vec![Keithley6430Option::default().channel_spec()],
            Self::KeithleyElectrometer => vec![KeithleyElectrometerModel::default().channel_spec()],
            Self::Keithley236 => vec![keithley237::capabilities::k236_channel_spec()],
            Self::Keithley237 => vec![keithley237::default_channel_spec()],
            Self::Keithley238 => vec![keithley237::capabilities::k238_channel_spec()],
            Self::ExternalDmm => vec![SmuChannelSpec {
                channel_id: 1,
                label: "DMM Input CH1 (Measure Only)".to_string(),
                module_label: "External Precision DMM Detector".to_string(),
                envelope: SmuEnvelope {
                    max_voltage_v: 1000.0,
                    max_current_a: 10.0,
                    max_power_w: 0.0,
                    min_current_resolution_a: 1e-12,
                    four_quadrant: false,
                    supports_4w_kelvin: true,
                    supports_guard: true,
                    supports_triax: false,
                    supports_pulse: false,
                    hv_interlock_threshold_v: None,
                    nplc_min: 0.0005,
                    nplc_max: 100.0,
                },
            }],
            Self::KeysightU2722A => (1..=3)
                .map(|ch| SmuChannelSpec {
                    channel_id: ch,
                    label: format!("Channel {ch} (@{ch})"),
                    module_label: "U2722A Modular SMU Ch".to_string(),
                    envelope: SmuEnvelope {
                        max_voltage_v: 20.0,
                        max_current_a: 0.120,
                        max_power_w: 2.4,
                        min_current_resolution_a: 100e-12,
                        four_quadrant: true,
                        supports_4w_kelvin: true,
                        supports_guard: false,
                        supports_triax: false,
                        supports_pulse: false,
                        hv_interlock_threshold_v: None,
                        nplc_min: 0.1,
                        nplc_max: 255.0,
                    },
                })
                .collect(),
        }
    }
}

/// Command protocol dialect spoken by an SMU family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmuCommandDialect {
    Scpi,
    Hp4142Native,
    TspLua,
    Keithley23xDdc,
    Keithley487Ddc,
}

impl SmuCommandDialect {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Scpi => "SCPI (IEEE-488.2)",
            Self::Hp4142Native => "HP 4142B Native HP-IB",
            Self::TspLua => "Keithley TSP (Lua)",
            Self::Keithley23xDdc => "Keithley 236/237/238 IEEE-488.1 DDC",
            Self::Keithley487Ddc => "Keithley 487 IEEE-488.1 DDC",
        }
    }
}

/// Embedded offline reference documentation bundle for an SMU family.
#[derive(Debug, Clone, Copy)]
pub struct SmuReferenceDocs {
    pub family: SmuFamily,
    pub operation_md: &'static str,
    pub communication_md: &'static str,
    pub service_md: &'static str,
}

/// Plug-in module types supported by the HP / Agilent 4142B 8-slot modular mainframe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Hp4142ModuleKind {
    #[default]
    Empty,
    /// HP 41420A High Power SMU (occupies 2 slots: ±200 V, ±1 A, 14 W, 20 fA resolution, pulsed)
    Hp41420AHpsmu,
    /// HP 41421B Medium Power SMU (1 slot: ±100 V, ±100 mA, 2 W, 20 fA resolution)
    Hp41421BMpsmu,
    /// HP 41422A High Current Unit (2 slots: ±10 V, ±10 A pulsed, 100 µs min pulse)
    Hp41422AHcu,
    /// HP 41423A High Voltage Unit (2 slots: ±1000 V, ±10 mA)
    Hp41423AHvu,
    /// HP 41424A Voltage Source / Voltage Monitor Unit (1 slot: ±40 V / ±100 mA VS + VM)
    Hp41424AVsVmu,
    /// HP 41425A Analog Feedback Unit (1 slot)
    Hp41425AAfu,
    /// Mainframe Ground Unit (GNDU — 0 V common return, up to 1.6 A sink/source)
    Gndu,
}

impl Hp4142ModuleKind {
    pub const ALL_PLUGINS: [Self; 7] = [
        Self::Empty,
        Self::Hp41420AHpsmu,
        Self::Hp41421BMpsmu,
        Self::Hp41422AHcu,
        Self::Hp41423AHvu,
        Self::Hp41424AVsVmu,
        Self::Hp41425AAfu,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Empty => "Empty Slot",
            Self::Hp41420AHpsmu => "41420A HPSMU (±200 V / ±1 A)",
            Self::Hp41421BMpsmu => "41421B MPSMU (±100 V / ±100 mA)",
            Self::Hp41422AHcu => "41422A HCU (±10 V / ±10 A Pulsed)",
            Self::Hp41423AHvu => "41423A HVU (±1000 V / ±10 mA)",
            Self::Hp41424AVsVmu => "41424A VS/VMU (±40 V / ±100 mA)",
            Self::Hp41425AAfu => "41425A AFU (Analog Feedback)",
            Self::Gndu => "GNDU (0 V Mainframe Ground Unit)",
        }
    }

    pub const fn slot_width(self) -> u8 {
        match self {
            Self::Hp41420AHpsmu | Self::Hp41422AHcu | Self::Hp41423AHvu => 2,
            _ => 1,
        }
    }

    pub fn envelope(self) -> Option<SmuEnvelope> {
        match self {
            Self::Empty | Self::Hp41425AAfu => None,
            Self::Hp41420AHpsmu => Some(SmuEnvelope {
                max_voltage_v: 200.0,
                max_current_a: 1.0,
                max_power_w: 14.0,
                min_current_resolution_a: 20e-15,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: true,
                hv_interlock_threshold_v: Some(40.0),
                nplc_min: 0.01,
                nplc_max: 16.0,
            }),
            Self::Hp41421BMpsmu => Some(SmuEnvelope {
                max_voltage_v: 100.0,
                max_current_a: 0.1,
                max_power_w: 2.0,
                min_current_resolution_a: 20e-15,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: Some(40.0),
                nplc_min: 0.01,
                nplc_max: 16.0,
            }),
            Self::Hp41422AHcu => Some(SmuEnvelope {
                max_voltage_v: 10.0,
                max_current_a: 10.0,
                max_power_w: 100.0,
                min_current_resolution_a: 1e-6,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: true,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 1.0,
            }),
            Self::Hp41423AHvu => Some(SmuEnvelope {
                max_voltage_v: 1000.0,
                max_current_a: 0.01,
                max_power_w: 10.0,
                min_current_resolution_a: 1e-12,
                four_quadrant: true,
                supports_4w_kelvin: false,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: Some(40.0),
                nplc_min: 0.01,
                nplc_max: 16.0,
            }),
            Self::Hp41424AVsVmu => Some(SmuEnvelope {
                max_voltage_v: 40.0,
                max_current_a: 0.1,
                max_power_w: 4.0,
                min_current_resolution_a: 1e-9,
                four_quadrant: false,
                supports_4w_kelvin: false,
                supports_guard: false,
                supports_triax: false,
                supports_pulse: false,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 16.0,
            }),
            Self::Gndu => Some(SmuEnvelope {
                max_voltage_v: 0.0,
                max_current_a: 1.6,
                max_power_w: 0.0,
                min_current_resolution_a: 1e-6,
                four_quadrant: false,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 16.0,
            }),
        }
    }
}

/// 8-slot modular plug-in configuration for an HP / Agilent 4142B mainframe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hp4142SlotConfig {
    pub slots: [Hp4142ModuleKind; 8],
}

impl Default for Hp4142SlotConfig {
    fn default() -> Self {
        Self::default_rack()
    }
}

impl Hp4142SlotConfig {
    /// Representative bench rack: Slot 1 = 41420A HPSMU, Slot 3 = 41421B MPSMU, Slot 4 = 41421B MPSMU.
    pub fn default_rack() -> Self {
        Self {
            slots: [
                Hp4142ModuleKind::Hp41420AHpsmu,
                Hp4142ModuleKind::Empty, // Occupied by 2-slot 41420A in Slot 1
                Hp4142ModuleKind::Hp41421BMpsmu,
                Hp4142ModuleKind::Hp41421BMpsmu,
                Hp4142ModuleKind::Hp41424AVsVmu,
                Hp4142ModuleKind::Empty,
                Hp4142ModuleKind::Empty,
                Hp4142ModuleKind::Empty,
            ],
        }
    }

    /// Parses an HP 4142B `UNT?` reply (comma-separated module codes across slots 1..8) into slot config.
    pub fn from_unt_reply(reply: &str) -> Self {
        let mut slots = [Hp4142ModuleKind::Empty; 8];
        for (idx, tok) in reply.split(',').take(8).enumerate() {
            let code = tok.trim().split(';').next().unwrap_or("").trim();
            slots[idx] = match code {
                "41420A" => Hp4142ModuleKind::Hp41420AHpsmu,
                "41421B" | "41421A" => Hp4142ModuleKind::Hp41421BMpsmu,
                "41422A" => Hp4142ModuleKind::Hp41422AHcu,
                "41423A" => Hp4142ModuleKind::Hp41423AHvu,
                "41424A" => Hp4142ModuleKind::Hp41424AVsVmu,
                "41425A" => Hp4142ModuleKind::Hp41425AAfu,
                _ => Hp4142ModuleKind::Empty,
            };
        }
        Self { slots }
    }

    pub fn active_channels(&self) -> Vec<SmuChannelSpec> {
        let mut out = Vec::new();
        for (idx, kind) in self.slots.iter().enumerate() {
            if let Some(env) = kind.envelope() {
                let slot_num = (idx + 1) as u8;
                out.push(SmuChannelSpec {
                    channel_id: slot_num,
                    label: format!("Slot {slot_num} — {}", kind.label()),
                    module_label: kind.label().to_string(),
                    envelope: env,
                });
            }
        }
        out
    }
}

/// Voltage, current, power, and capability envelope for a single SMU channel or module.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SmuEnvelope {
    pub max_voltage_v: f64,
    pub max_current_a: f64,
    pub max_power_w: f64,
    pub min_current_resolution_a: f64,
    pub four_quadrant: bool,
    pub supports_4w_kelvin: bool,
    pub supports_guard: bool,
    pub supports_triax: bool,
    pub supports_pulse: bool,
    pub hv_interlock_threshold_v: Option<f64>,
    pub nplc_min: f64,
    pub nplc_max: f64,
}

impl SmuEnvelope {
    /// Checks whether a requested `(voltage_v, current_a)` operating point lies within the
    /// channel's voltage, current, and power safe operating area (SOA).
    pub fn validate_operating_point(&self, voltage_v: f64, current_a: f64) -> Result<(), String> {
        if !voltage_v.is_finite() || !current_a.is_finite() {
            return Err("Voltage and current limits must be finite numbers".to_string());
        }
        if voltage_v.abs() > self.max_voltage_v + 1e-9 {
            return Err(format!(
                "Requested {:.3} V exceeds channel limit ±{:.1} V",
                voltage_v, self.max_voltage_v
            ));
        }
        if current_a.abs() > self.max_current_a + 1e-12 {
            return Err(format!(
                "Requested {:.4} A exceeds channel limit ±{:.3} A",
                current_a, self.max_current_a
            ));
        }
        let power = (voltage_v * current_a).abs();
        if self.max_power_w > 0.0 && power > self.max_power_w * 1.001 {
            return Err(format!(
                "Requested V×I envelope ({power:.2} W) exceeds channel power SOA ({:.1} W)",
                self.max_power_w
            ));
        }
        Ok(())
    }
}

/// Description of one addressable SMU channel (or HP 4142B slot).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmuChannelSpec {
    pub channel_id: u8,
    pub label: String,
    pub module_label: String,
    pub envelope: SmuEnvelope,
}

/// Source function for an SMU channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SmuSourceMode {
    #[default]
    Voltage,
    Current,
}

impl SmuSourceMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Voltage => "Force V / Measure I",
            Self::Current => "Force I / Measure V",
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Self::Voltage => "V",
            Self::Current => "A",
        }
    }
}

/// Sense wiring topology for an SMU channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SmuSenseMode {
    #[default]
    TwoWire,
    FourWireKelvin,
}

impl SmuSenseMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::TwoWire => "2-Wire Local",
            Self::FourWireKelvin => "4-Wire Kelvin Remote",
        }
    }
}

/// Hardware safety interlock status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SmuInterlockState {
    ClosedReady,
    OpenTripped,
    NotApplicable,
    #[default]
    Unknown,
}

impl SmuInterlockState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ClosedReady => "INTERLOCK CLOSED (READY)",
            Self::OpenTripped => "INTERLOCK OPEN (HV BLOCKED)",
            Self::NotApplicable => "NO HW INTERLOCK",
            Self::Unknown => "INTERLOCK UNKNOWN",
        }
    }
}

fn default_smu_line_freq_hz() -> f64 {
    60.0
}

/// Channel configuration issued before sourcing a sweep point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmuChannelSetup {
    pub channel_id: u8,
    pub source_mode: SmuSourceMode,
    pub source_level: f64,
    pub compliance_limit: f64,
    pub sense_mode: SmuSenseMode,
    pub guard_enabled: bool,
    pub nplc: f64,
    pub pulse_mode: bool,
    pub pulse_width_ms: f64,
    /// Mains line frequency in Hz (50.0 or 60.0), used for line-cycle integration selection (e.g. K237 `S3X` vs `S2X`).
    #[serde(default = "default_smu_line_freq_hz")]
    pub line_freq_hz: f64,
}

/// Single measured V/I operating point returned by an SMU channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmuPointReading {
    pub timestamp: DateTime<Utc>,
    pub channel_id: u8,
    pub v_forced: f64,
    pub i_forced: f64,
    pub v_measured: f64,
    pub i_measured: f64,
    pub compliance_hit: bool,
    pub power_w: f64,
}

/// Threshold above which a numeric reply (`9.9E37`, `9.91E+37`, etc.) is rejected as an
/// IEEE-488 / SCPI instrument overload or NaN sentinel rather than stored as a measurement.
pub const SMU_OVERLOAD_THRESHOLD: f64 = 9.9e36;

/// Deterministic command generator & reply parser for all 5 supported SMU families.
pub struct SmuProtocol;

impl SmuProtocol {
    /// Returns the identification query command for the given family.
    pub const fn idn_command(family: SmuFamily) -> &'static str {
        match family {
            SmuFamily::Keithley2400
            | SmuFamily::Keithley2450Series
            | SmuFamily::KeysightU2722A
            | SmuFamily::Keithley6430
            | SmuFamily::KeithleyElectrometer
            | SmuFamily::Hp4142B
            | SmuFamily::Keithley2600Series
            | SmuFamily::ExternalDmm => "*IDN?",
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => "U0X",
        }
    }

    /// Model-aware identification query (Keithley 487 uses DDC `U0X` rather than `*IDN?`).
    pub const fn electrometer_idn_command(model: KeithleyElectrometerModel) -> &'static str {
        match model {
            KeithleyElectrometerModel::K487 => "U0X",
            _ => "*IDN?",
        }
    }

    /// Returns the unconditional emergency output-OFF command(s) for the family.
    pub fn emergency_off_commands(family: SmuFamily) -> Vec<String> {
        match family {
            SmuFamily::Keithley2400 | SmuFamily::Keithley2450Series | SmuFamily::Keithley6430 => {
                vec![":ABOR".to_string(), ":OUTP OFF".to_string()]
            }
            SmuFamily::KeithleyElectrometer => vec![
                ":OUTP OFF".to_string(),
                ":SOUR:VOLT:STAT OFF".to_string(),
                ":SYST:ZCH ON".to_string(),
            ],
            SmuFamily::Hp4142B => vec!["CL".to_string()],
            SmuFamily::Keithley2600Series => vec![
                "smua.source.output = 0".to_string(),
                "smub.source.output = 0".to_string(),
            ],
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
                vec!["N0X".to_string()]
            }
            SmuFamily::KeysightU2722A => vec!["OUTP OFF, (@1:3)".to_string()],
            SmuFamily::ExternalDmm => Vec::new(),
        }
    }

    /// Model-aware emergency output-OFF commands for Keithley Electrometers (handles 487 DDC).
    pub fn electrometer_off_commands(model: KeithleyElectrometerModel) -> Vec<String> {
        match model {
            KeithleyElectrometerModel::K487 => vec!["O0X".to_string(), "C1X".to_string()],
            KeithleyElectrometerModel::K6485 => vec![":SYST:ZCH ON".to_string()],
            KeithleyElectrometerModel::K6487 => vec![
                ":SOUR:VOLT:STAT OFF".to_string(),
                ":SOUR:VOLT 0".to_string(),
                ":SYST:ZCH ON".to_string(),
            ],
            KeithleyElectrometerModel::K6517
            | KeithleyElectrometerModel::K6517A
            | KeithleyElectrometerModel::K6517B => vec![
                ":OUTP OFF".to_string(),
                ":SOUR:VOLT 0".to_string(),
                ":SYST:ZCH ON".to_string(),
            ],
        }
    }

    /// Returns the dialect-specific post-`clear()` GPIB reset command(s) for Reset All.
    pub fn emergency_reset_commands(family: SmuFamily) -> Vec<String> {
        match family {
            SmuFamily::Keithley2400
            | SmuFamily::Keithley2450Series
            | SmuFamily::Keithley6430
            | SmuFamily::KeithleyElectrometer
            | SmuFamily::KeysightU2722A
            | SmuFamily::ExternalDmm => vec!["*RST".to_string(), "*CLS".to_string()],
            SmuFamily::Keithley2600Series => vec!["reset()".to_string()],
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
                vec!["J0X".to_string()]
            }
            SmuFamily::Hp4142B => vec![
                "DZ".to_string(),
                "*RST".to_string(),
                "*CLS".to_string(),
                "CL".to_string(),
            ],
        }
    }

    /// Executes the full dialect-specific Reset All sequence on an SMU session:
    /// Output OFF -> `clear()` -> dialect-specific reset.
    pub fn emergency_reset_session(
        session: &mut dyn GpibSession,
        family: SmuFamily,
    ) -> Result<(), TransportError> {
        let t = Duration::from_secs(3);
        let mut first_err: Option<TransportError> = None;
        for cmd in Self::emergency_off_commands(family) {
            if let Err(e) = session.write(&cmd, t) {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
        if let Err(e) = session.clear() {
            if first_err.is_none() {
                first_err = Some(e);
            }
        }
        for cmd in Self::emergency_reset_commands(family) {
            if let Err(e) = session.write(&cmd, t) {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
        // Drain / verify the instrument error queue or error status word after reset.
        match family {
            SmuFamily::Keithley2400 | SmuFamily::Keithley6430 => {
                let _ = Self::check_keithley2400_error_queue(session);
            }
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
                let _ = Self::check_keithley237_error_status(session, true);
            }
            _ => {}
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    /// Queries the Keithley 2400/6430 SCPI error queue (`:SYST:ERR?`) and returns an error if
    /// any non-zero error code (e.g. `-222, Data out of range`) was recorded by the instrument.
    pub fn check_keithley2400_error_queue(session: &mut dyn GpibSession) -> Result<(), String> {
        let t = Duration::from_secs(3);
        let mut errors = Vec::new();
        for _ in 0..16 {
            let reply = session
                .query(":SYST:ERR?", t)
                .map_err(|e| format!("Keithley 2400 :SYST:ERR? query failed: {e}"))?;
            let trimmed = reply.trim();
            let code_str = trimmed.split(',').next().unwrap_or(trimmed).trim();
            let code = code_str
                .parse::<i32>()
                .map_err(|_| format!("Unparseable Keithley 2400 :SYST:ERR? reply: {reply:?}"))?;
            if code == 0 {
                break;
            }
            errors.push(trimmed.to_string());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Keithley 2400 error queue reported: {}",
                errors.join("; ")
            ))
        }
    }

    /// Verifies that Keithley 2400/6430 output actually enabled after `:OUTP ON` and that
    /// the rear-panel output-enable interlock line is not open/tripped (`:OUTP:ENAB:TRIP?`, `:OUTP?`;
    /// Series 2400 User's Manual pp. 13-6, 18-56).
    pub fn verify_keithley2400_output_on(session: &mut dyn GpibSession) -> Result<(), String> {
        let t = Duration::from_secs(3);
        let trip_reply = session
            .query(":OUTP:ENAB:TRIP?", t)
            .map_err(|e| format!("Keithley 2400 :OUTP:ENAB:TRIP? query failed: {e}"))?;
        let trip_norm = trip_reply.trim().to_ascii_uppercase();
        if trip_norm == "1" || trip_norm == "+1" || trip_norm == "ON" {
            return Err(
                "Keithley 2400 output-enable interlock is open/tripped (:OUTP:ENAB:TRIP? = 1)"
                    .to_string(),
            );
        }
        let outp_reply = session
            .query(":OUTP?", t)
            .map_err(|e| format!("Keithley 2400 :OUTP? query failed: {e}"))?;
        let outp_norm = outp_reply.trim().to_ascii_uppercase();
        if outp_norm != "1" && outp_norm != "+1" && outp_norm != "ON" {
            return Err(format!(
                "Keithley 2400 output failed to turn ON (:OUTP? returned {outp_reply:?})"
            ));
        }
        Ok(())
    }

    /// Queries the Keithley 236/237/238 error status word (`U1X`) and returns an error if any
    /// error bit is set (such as IDDC, IDDCO, Interlock Present, Illegal Range, or In Standby;
    /// Operator's Manual pp. 3-12, 3-44).
    pub fn check_keithley237_error_status(
        session: &mut dyn GpibSession,
        allow_standby: bool,
    ) -> Result<(), String> {
        let reply = session
            .query("U1X", Duration::from_secs(3))
            .map_err(|e| format!("Keithley 237 U1X error-status query failed: {e}"))?;
        let active: Vec<&'static str> = keithley237::parse_u1_error_status(&reply)
            .into_iter()
            .filter(|desc| !(allow_standby && *desc == "In Standby"))
            .collect();
        if active.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Keithley 237 U1X reported error status: {}",
                active.join(", ")
            ))
        }
    }

    /// Generates the OEM-accurate command sequence to configure a channel before output enable.
    pub fn configure_channel_commands(family: SmuFamily, cfg: &SmuChannelSetup) -> Vec<String> {
        let mut cmds = Vec::new();
        match family {
            SmuFamily::Keithley2400 | SmuFamily::Keithley6430 => {
                // Establish a deterministic known start state (Series 2400 User's Manual pp. 18-58, 18-59).
                cmds.push("*RST".to_string());
                let rsen = if cfg.sense_mode == SmuSenseMode::FourWireKelvin {
                    "ON"
                } else {
                    "OFF"
                };
                cmds.push(format!(":SYST:RSEN {rsen}"));
                if family == SmuFamily::Keithley6430 && cfg.guard_enabled {
                    cmds.push(":SYST:GUAR CABL".to_string());
                }
                // Explicit 5-element data format and concurrent V+I measurement set.
                cmds.push(":FORM:ELEM VOLT,CURR,RES,TIME,STAT".to_string());
                cmds.push(":SENS:FUNC:CONC ON".to_string());
                cmds.push(":SENS:FUNC:OFF:ALL".to_string());
                cmds.push(":SENS:FUNC:ON \"VOLT\",\"CURR\"".to_string());
                match cfg.source_mode {
                    SmuSourceMode::Voltage => {
                        cmds.push(":SOUR:FUNC VOLT".to_string());
                        cmds.push(":SOUR:VOLT:MODE FIXED".to_string());
                        cmds.push(":SOUR:VOLT:RANG:AUTO ON".to_string());
                        cmds.push(":SENS:CURR:RANG:AUTO ON".to_string());
                        cmds.push(format!(
                            ":SENS:CURR:PROT {:.6E}",
                            cfg.compliance_limit.abs()
                        ));
                        cmds.push(format!(":SENS:CURR:NPLC {:.3}", cfg.nplc.clamp(0.01, 10.0)));
                        if family == SmuFamily::Keithley2400 && cfg.pulse_mode {
                            // Keithley 2430 Pulse Mode (User's Manual p. 18-69): 0.15 ms .. 5.0 ms.
                            let width_s = (cfg.pulse_width_ms * 1e-3).clamp(1.5e-4, 5.0e-3);
                            cmds.push(":SOUR:FUNC:SHAP PULS".to_string());
                            cmds.push(format!(":SOUR:PULS:WIDT {width_s:.6}"));
                        }
                        cmds.push(format!(":SOUR:VOLT:LEV {:.6}", cfg.source_level));
                    }
                    SmuSourceMode::Current => {
                        cmds.push(":SOUR:FUNC CURR".to_string());
                        cmds.push(":SOUR:CURR:MODE FIXED".to_string());
                        cmds.push(":SOUR:CURR:RANG:AUTO ON".to_string());
                        cmds.push(":SENS:VOLT:RANG:AUTO ON".to_string());
                        cmds.push(format!(":SENS:VOLT:PROT {:.4}", cfg.compliance_limit.abs()));
                        cmds.push(format!(":SENS:VOLT:NPLC {:.3}", cfg.nplc.clamp(0.01, 10.0)));
                        if family == SmuFamily::Keithley2400 && cfg.pulse_mode {
                            let width_s = (cfg.pulse_width_ms * 1e-3).clamp(1.5e-4, 5.0e-3);
                            cmds.push(":SOUR:FUNC:SHAP PULS".to_string());
                            cmds.push(format!(":SOUR:PULS:WIDT {width_s:.6}"));
                        }
                        cmds.push(format!(":SOUR:CURR:LEV {:.6E}", cfg.source_level));
                    }
                }
            }
            SmuFamily::Keithley2450Series => {
                cmds.extend(Keithley2450Config::default().configure_channel_commands(cfg));
            }
            SmuFamily::KeithleyElectrometer => {
                cmds.push(":SYST:ZCH OFF".to_string());
                cmds.push(":SENS:FUNC 'CURR'".to_string());
                cmds.push(format!(":SENS:CURR:NPLC {:.3}", cfg.nplc.clamp(0.01, 10.0)));
                cmds.push(format!(":SOUR:VOLT {:.6}", cfg.source_level));
            }
            SmuFamily::Hp4142B => {
                // FMT 1 = ASCII with header; MM 1 = spot measurement on channel
                cmds.push("FMT 1".to_string());
                cmds.push(format!("MM 1,{}", cfg.channel_id));
                match cfg.source_mode {
                    SmuSourceMode::Voltage => {
                        cmds.push(format!(
                            "DV {},0,{:.6},{:.6E}",
                            cfg.channel_id,
                            cfg.source_level,
                            cfg.compliance_limit.abs()
                        ));
                    }
                    SmuSourceMode::Current => {
                        cmds.push(format!(
                            "DI {},0,{:.6E},{:.4}",
                            cfg.channel_id,
                            cfg.source_level,
                            cfg.compliance_limit.abs()
                        ));
                    }
                }
            }
            SmuFamily::Keithley2600Series => {
                let smu = if cfg.channel_id % 2 == 0 {
                    "smub"
                } else {
                    "smua"
                };
                let sense = if cfg.sense_mode == SmuSenseMode::FourWireKelvin {
                    format!("{smu}.SENSE_REMOTE")
                } else {
                    format!("{smu}.SENSE_LOCAL")
                };
                cmds.push(format!("{smu}.sense = {sense}"));
                cmds.push(format!(
                    "{smu}.measure.nplc = {:.4}",
                    cfg.nplc.clamp(0.001, 25.0)
                ));
                match cfg.source_mode {
                    SmuSourceMode::Voltage => {
                        cmds.push(format!("{smu}.source.func = {smu}.OUTPUT_DCVOLTS"));
                        cmds.push(format!(
                            "{smu}.source.limiti = {:.6E}",
                            cfg.compliance_limit.abs()
                        ));
                        cmds.push(format!("{smu}.source.levelv = {:.6}", cfg.source_level));
                    }
                    SmuSourceMode::Current => {
                        cmds.push(format!("{smu}.source.func = {smu}.OUTPUT_DCAMPS"));
                        cmds.push(format!(
                            "{smu}.source.limitv = {:.4}",
                            cfg.compliance_limit.abs()
                        ));
                        cmds.push(format!("{smu}.source.leveli = {:.6E}", cfg.source_level));
                    }
                }
            }
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
                cmds.extend(keithley237::build_dc_step_commands(cfg));
            }
            SmuFamily::ExternalDmm => {
                cmds.push(":CONF:VOLT:DC AUTO".to_string());
            }
            SmuFamily::KeysightU2722A => {
                let ch = cfg.channel_id.clamp(1, 3);
                match cfg.source_mode {
                    SmuSourceMode::Voltage => {
                        cmds.push(format!("SOUR:VOLT:RANG R20V, (@{ch})"));
                        cmds.push(format!(
                            "SOUR:CURR:LIM {:.6E}, (@{ch})",
                            cfg.compliance_limit.abs()
                        ));
                        cmds.push(format!(
                            "SENS:CURR:NPLC {:.2}, (@{ch})",
                            cfg.nplc.clamp(0.1, 255.0)
                        ));
                        cmds.push(format!("SOUR:VOLT {:.6}, (@{ch})", cfg.source_level));
                    }
                    SmuSourceMode::Current => {
                        cmds.push(format!("SOUR:CURR:RANG R120mA, (@{ch})"));
                        cmds.push(format!(
                            "SOUR:VOLT:LIM {:.4}, (@{ch})",
                            cfg.compliance_limit.abs()
                        ));
                        cmds.push(format!(
                            "SENS:VOLT:NPLC {:.2}, (@{ch})",
                            cfg.nplc.clamp(0.1, 255.0)
                        ));
                        cmds.push(format!("SOUR:CURR {:.6E}, (@{ch})", cfg.source_level));
                    }
                }
            }
        }
        cmds
    }

    /// Returns the OEM-accurate command to update only the source level on subsequent
    /// sweep or Delta-mode polarity points (after initial channel configuration).
    pub fn set_source_level_command(family: SmuFamily, cfg: &SmuChannelSetup) -> String {
        match family {
            SmuFamily::Keithley2400 | SmuFamily::Keithley6430 => match cfg.source_mode {
                SmuSourceMode::Voltage => format!(":SOUR:VOLT:LEV {:.6}", cfg.source_level),
                SmuSourceMode::Current => format!(":SOUR:CURR:LEV {:.6E}", cfg.source_level),
            },
            SmuFamily::Keithley2450Series => {
                Keithley2450Config::default().set_source_level_command(cfg)
            }
            SmuFamily::KeithleyElectrometer => format!(":SOUR:VOLT {:.6}", cfg.source_level),
            SmuFamily::Hp4142B => match cfg.source_mode {
                SmuSourceMode::Voltage => format!(
                    "DV {},0,{:.6},{:.6E}",
                    cfg.channel_id,
                    cfg.source_level,
                    cfg.compliance_limit.abs()
                ),
                SmuSourceMode::Current => format!(
                    "DI {},0,{:.6E},{:.4}",
                    cfg.channel_id,
                    cfg.source_level,
                    cfg.compliance_limit.abs()
                ),
            },
            SmuFamily::Keithley2600Series => {
                let smu = if cfg.channel_id % 2 == 0 {
                    "smub"
                } else {
                    "smua"
                };
                match cfg.source_mode {
                    SmuSourceMode::Voltage => {
                        format!("{smu}.source.levelv = {:.6}", cfg.source_level)
                    }
                    SmuSourceMode::Current => {
                        format!("{smu}.source.leveli = {:.6E}", cfg.source_level)
                    }
                }
            }
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
                format!("B{:.6E},0,0X", cfg.source_level)
            }
            SmuFamily::ExternalDmm => "*OPC?".to_string(),
            SmuFamily::KeysightU2722A => {
                let ch = cfg.channel_id.clamp(1, 3);
                match cfg.source_mode {
                    SmuSourceMode::Voltage => format!("SOUR:VOLT {:.6}, (@{ch})", cfg.source_level),
                    SmuSourceMode::Current => {
                        format!("SOUR:CURR {:.6E}, (@{ch})", cfg.source_level)
                    }
                }
            }
        }
    }

    /// Model-aware electrometer configuration commands (handles 6517/A/B, 6485, 6487, and 487 DDC).
    pub fn configure_electrometer_commands(
        model: KeithleyElectrometerModel,
        cfg: &SmuChannelSetup,
    ) -> Vec<String> {
        match model {
            KeithleyElectrometerModel::K487 => vec![
                "C0X".to_string(),
                "G1X".to_string(),
                format!("V{:.4},0,1X", cfg.source_level),
            ],
            KeithleyElectrometerModel::K6485 => vec![
                ":SYST:ZCH OFF".to_string(),
                ":SENS:FUNC 'CURR'".to_string(),
                format!(":SENS:CURR:NPLC {:.3}", cfg.nplc.clamp(0.01, 60.0)),
            ],
            KeithleyElectrometerModel::K6487 => vec![
                ":SYST:ZCH OFF".to_string(),
                format!(":SENS:CURR:NPLC {:.3}", cfg.nplc.clamp(0.01, 60.0)),
                format!(
                    ":SOUR:VOLT:ILIM {:.6E}",
                    cfg.compliance_limit.abs().clamp(25e-6, 25e-3)
                ),
                format!(":SOUR:VOLT {:.6}", cfg.source_level),
            ],
            KeithleyElectrometerModel::K6517
            | KeithleyElectrometerModel::K6517A
            | KeithleyElectrometerModel::K6517B => vec![
                ":SYST:ZCH OFF".to_string(),
                ":SENS:FUNC 'CURR'".to_string(),
                format!(":SENS:CURR:NPLC {:.3}", cfg.nplc.clamp(0.01, 10.0)),
                ":SOUR:VOLT:MCON ON".to_string(),
                format!(":SOUR:VOLT {:.6}", cfg.source_level),
            ],
        }
    }

    /// Model-aware electrometer output-enable command.
    pub fn electrometer_output_on_command(model: KeithleyElectrometerModel) -> Option<String> {
        match model {
            KeithleyElectrometerModel::K487 => Some("O1X".to_string()),
            KeithleyElectrometerModel::K6485 => None,
            KeithleyElectrometerModel::K6487 => Some(":SOUR:VOLT:STAT ON".to_string()),
            KeithleyElectrometerModel::K6517
            | KeithleyElectrometerModel::K6517A
            | KeithleyElectrometerModel::K6517B => Some(":OUTP ON".to_string()),
        }
    }

    /// Returns the output-enable command for a channel.
    pub fn output_on_command(family: SmuFamily, channel_id: u8) -> String {
        match family {
            SmuFamily::Keithley2400
            | SmuFamily::Keithley2450Series
            | SmuFamily::Keithley6430
            | SmuFamily::KeithleyElectrometer => ":OUTP ON".to_string(),
            SmuFamily::Hp4142B => format!("CN {channel_id}"),
            SmuFamily::Keithley2600Series => {
                if channel_id % 2 == 0 {
                    "smub.source.output = smub.OUTPUT_ON".to_string()
                } else {
                    "smua.source.output = smua.OUTPUT_ON".to_string()
                }
            }
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
                "N1X".to_string()
            }
            SmuFamily::KeysightU2722A => format!("OUTP ON, (@{})", channel_id.clamp(1, 3)),
            SmuFamily::ExternalDmm => "*OPC?".to_string(),
        }
    }

    /// Returns the spot V/I measurement query for a channel.
    pub fn measure_iv_query(family: SmuFamily, channel_id: u8) -> String {
        match family {
            SmuFamily::Keithley2400 | SmuFamily::Keithley6430 | SmuFamily::KeithleyElectrometer => {
                ":READ?".to_string()
            }
            SmuFamily::Keithley2450Series => Keithley2450Config::default().measure_iv_query(),
            SmuFamily::Hp4142B => "XE".to_string(),
            SmuFamily::Keithley2600Series => {
                if channel_id % 2 == 0 {
                    "print(smub.measure.iv())".to_string()
                } else {
                    "print(smua.measure.iv())".to_string()
                }
            }
            SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238 => {
                "H0X".to_string()
            }
            SmuFamily::KeysightU2722A => format!("MEAS:CURR? (@{})", channel_id.clamp(1, 3)),
            SmuFamily::ExternalDmm => ":READ?".to_string(),
        }
    }

    /// Parses a Keithley 2400 `:READ?` 5-field CSV reply (`V,I,R,T,STAT`) into `(voltage, current, compliance_hit)`.
    ///
    /// Rejects malformed replies, non-printable control characters, non-finite values (`NaN`, `inf`),
    /// and IEEE-488/SCPI overload sentinels (`>= 9.9e36`).
    pub fn parse_keithley2400_read(reply: &str) -> Result<(f64, f64, bool), String> {
        let trimmed = reply.trim();
        if trimmed.is_empty() {
            return Err("Empty Keithley 2400 :READ? reply".to_string());
        }
        if trimmed
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            return Err(format!(
                "Unprintable control character in Keithley 2400 :READ? reply: {reply:?}"
            ));
        }
        let parts: Vec<&str> = trimmed.split(',').collect();
        if parts.len() != 5 {
            return Err(format!(
                "Expected 5-element Keithley 2400 :READ? reply (V,I,R,T,STAT), got {} element(s): {reply:?}",
                parts.len()
            ));
        }
        let v = parts[0]
            .trim()
            .parse::<f64>()
            .map_err(|e| format!("Invalid K2400 voltage: {e}"))?;
        let i = parts[1]
            .trim()
            .parse::<f64>()
            .map_err(|e| format!("Invalid K2400 current: {e}"))?;
        let r = parts[2]
            .trim()
            .parse::<f64>()
            .map_err(|e| format!("Invalid K2400 resistance field: {e}"))?;
        let t = parts[3]
            .trim()
            .parse::<f64>()
            .map_err(|e| format!("Invalid K2400 timestamp field: {e}"))?;
        if !v.is_finite() || !i.is_finite() || !r.is_finite() || !t.is_finite() {
            return Err(format!(
                "Non-finite Keithley 2400 :READ? measurement: {reply:?}"
            ));
        }
        if v.abs() >= SMU_OVERLOAD_THRESHOLD || i.abs() >= SMU_OVERLOAD_THRESHOLD {
            return Err(format!(
                "Overload sentinel in Keithley 2400 :READ? reply: {reply:?}"
            ));
        }
        // Bit 3 (0x08) in status word indicates real compliance hit on Keithley 2400.
        // Reject non-finite or overload status words so they cannot saturate to u64::MAX
        // and masquerade as a compliance hit.
        let bits = parts[4]
            .trim()
            .parse::<f64>()
            .map_err(|e| format!("Invalid K2400 status word: {e}"))?;
        if !bits.is_finite() || bits < 0.0 || bits >= SMU_OVERLOAD_THRESHOLD {
            return Err(format!(
                "Invalid or overload K2400 status word in :READ? reply: {reply:?}"
            ));
        }
        let compliance = ((bits as u64) & 0x08) != 0;
        Ok((v, i, compliance))
    }

    /// Parses a Keithley 26xx `print(smua.measure.iv())` tab/whitespace-separated `I  V` reply.
    ///
    /// Rejects non-printable characters, unparseable tokens, non-finite values, and overload sentinels.
    pub fn parse_keithley26xx_iv(reply: &str) -> Result<(f64, f64), String> {
        let trimmed = reply.trim();
        if trimmed.is_empty() {
            return Err("Empty Keithley 26xx iv() reply".to_string());
        }
        if trimmed
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            return Err(format!(
                "Unprintable control character in Keithley 26xx iv() reply: {reply:?}"
            ));
        }
        let toks: Vec<&str> = trimmed.split_whitespace().collect();
        if toks.len() < 2 {
            return Err(format!("Unexpected Keithley 26xx iv() reply: {reply:?}"));
        }
        let i = toks[0]
            .parse::<f64>()
            .map_err(|e| format!("Invalid Keithley 26xx current {reply:?}: {e}"))?;
        let v = toks[1]
            .parse::<f64>()
            .map_err(|e| format!("Invalid Keithley 26xx voltage {reply:?}: {e}"))?;
        if !i.is_finite() || !v.is_finite() {
            return Err(format!(
                "Non-finite Keithley 26xx iv() measurement: {reply:?}"
            ));
        }
        if i.abs() >= SMU_OVERLOAD_THRESHOLD || v.abs() >= SMU_OVERLOAD_THRESHOLD {
            return Err(format!(
                "Overload sentinel in Keithley 26xx iv() reply: {reply:?}"
            ));
        }
        // `smua.measure.iv()` returns (current, voltage).
        Ok((v, i))
    }

    /// Parses a single-scalar SCPI/HP4142B SMU reading reply (Keysight U2722A, HP 4142B, Electrometers).
    ///
    /// Rejects empty replies, control characters, incomplete exponents, non-finite values, and
    /// overload sentinels (`>= 9.9e36`).
    pub fn parse_single_scpi_reading(reply: &str) -> Result<f64, String> {
        let trimmed = reply.trim();
        if trimmed.is_empty() {
            return Err("Empty SMU measurement reply".to_string());
        }
        if trimmed
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            return Err(format!(
                "Unprintable control character in SMU reply: {reply:?}"
            ));
        }
        let first = trimmed.split(',').next().unwrap_or(trimmed).trim();
        if first.is_empty() {
            return Err(format!("Empty SMU measurement field: {reply:?}"));
        }
        // Strip optional HP 4142B 3-letter ASCII header prefix (e.g. `NAI+1.23E-03`) if present.
        let body = if first.len() > 3
            && first.as_bytes()[..3]
                .iter()
                .all(|b| b.is_ascii_alphabetic())
            && matches!(first.as_bytes()[3], b'+' | b'-' | b'0'..=b'9')
        {
            &first[3..]
        } else {
            first
        };
        // Strip only recognized trailing unit suffixes (never a bare 'E' from an incomplete exponent).
        let upper = body.to_ascii_uppercase();
        let unit_len = [
            "NADC", "UADC", "MADC", "KADC", "ADC", "NVDC", "UVDC", "MVDC", "KVDC", "VDC", "OHM",
            "NA", "UA", "MA", "KA", "A", "NV", "UV", "MV", "KV", "V",
        ]
        .iter()
        .find(|&&u| upper.ends_with(u) && upper.len() > u.len())
        .map(|u| u.len())
        .unwrap_or(0);
        let num_str = &body[..body.len() - unit_len];
        let val = num_str
            .parse::<f64>()
            .map_err(|e| format!("Invalid SMU measurement {reply:?}: {e}"))?;
        if !val.is_finite() {
            return Err(format!("Non-finite SMU measurement: {reply:?}"));
        }
        if val.abs() >= SMU_OVERLOAD_THRESHOLD {
            return Err(format!("Overload sentinel in SMU measurement: {reply:?}"));
        }
        Ok(val)
    }
}

/// RAII safety guard that forces all SMU outputs OFF on drop (abort, panic, or error unwind).
pub struct SmuOutputGuard<'a> {
    session: &'a mut dyn GpibSession,
    family: SmuFamily,
    armed: bool,
}

impl<'a> SmuOutputGuard<'a> {
    pub fn new(session: &'a mut dyn GpibSession, family: SmuFamily) -> Self {
        Self {
            session,
            family,
            armed: true,
        }
    }

    pub fn disarm_and_turn_off(mut self) -> Result<(), TransportError> {
        self.session.set_gate_mode(WriteGateMode::ReadOnly);
        for cmd in SmuProtocol::emergency_off_commands(self.family) {
            self.session.write(&cmd, Duration::from_secs(3))?;
        }
        self.armed = false;
        Ok(())
    }

    pub fn session_mut(&mut self) -> &mut dyn GpibSession {
        self.session
    }

    pub fn query_timeout(
        &mut self,
        cmd: &str,
        mode: WriteGateMode,
    ) -> Result<String, TransportError> {
        self.session.set_gate_mode(mode);
        self.session.query(cmd, Duration::from_secs(5))
    }
}

impl Drop for SmuOutputGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.session.set_gate_mode(WriteGateMode::ReadOnly);
            for cmd in SmuProtocol::emergency_off_commands(self.family) {
                let _ = self.session.write(&cmd, Duration::from_secs(2));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hp4142b_unt_reply_parses_modular_slots() {
        let cfg =
            Hp4142SlotConfig::from_unt_reply("41420A;0,0;0,41421B;0,41423A;0,0;0,41424A;0,0;0,0;0");
        assert_eq!(cfg.slots[0], Hp4142ModuleKind::Hp41420AHpsmu);
        assert_eq!(cfg.slots[2], Hp4142ModuleKind::Hp41421BMpsmu);
        assert_eq!(cfg.slots[3], Hp4142ModuleKind::Hp41423AHvu);
        assert_eq!(cfg.slots[5], Hp4142ModuleKind::Hp41424AVsVmu);
        let channels = cfg.active_channels();
        assert_eq!(channels.len(), 4);
        assert_eq!(channels[2].envelope.max_voltage_v, 1000.0);
    }

    #[test]
    fn smu_envelope_rejects_power_soa_violation() {
        let k2400 = &SmuFamily::Keithley2400.default_channels()[0].envelope;
        assert!(k2400.validate_operating_point(20.0, 1.0).is_ok());
        // 200 V * 1.0 A = 200 W > 22 W SOA
        assert!(k2400.validate_operating_point(200.0, 1.0).is_err());
        assert!(k2400.validate_operating_point(250.0, 0.01).is_err());
    }

    #[test]
    fn protocol_parses_k2400_and_k26xx_replies() {
        let (v, i, comp) = SmuProtocol::parse_keithley2400_read(
            "+5.000123E+00,+1.234567E-03,+4.050E+03,+12.3,+8.0",
        )
        .unwrap();
        assert!((v - 5.000123).abs() < 1e-6);
        assert!((i - 1.234567e-3).abs() < 1e-9);
        assert!(comp);

        let (v2, i2) = SmuProtocol::parse_keithley26xx_iv("2.50000e-03\t3.30010e+00\n").unwrap();
        assert!((v2 - 3.3001).abs() < 1e-6);
        assert!((i2 - 2.5e-3).abs() < 1e-9);
    }

    #[test]
    fn all_five_families_embed_non_empty_offline_docs() {
        for fam in SmuFamily::ALL {
            let docs = fam.reference_docs();
            assert!(
                !docs.operation_md.trim().is_empty(),
                "{fam:?} operation.md empty"
            );
            assert!(
                !docs.communication_md.trim().is_empty(),
                "{fam:?} communication.md empty"
            );
            assert!(
                !docs.service_md.trim().is_empty(),
                "{fam:?} service.md empty"
            );
        }
    }

    #[test]
    fn smu_dialect_specific_reset_all_sequences_match_oem_protocols() {
        assert_eq!(
            SmuProtocol::emergency_off_commands(SmuFamily::Keithley2400),
            vec![":ABOR", ":OUTP OFF"]
        );
        assert_eq!(
            SmuProtocol::emergency_reset_commands(SmuFamily::Keithley2400),
            vec!["*RST", "*CLS"]
        );
        assert_eq!(
            SmuProtocol::emergency_off_commands(SmuFamily::KeysightU2722A),
            vec!["OUTP OFF, (@1:3)"]
        );
        assert_eq!(
            SmuProtocol::emergency_reset_commands(SmuFamily::KeysightU2722A),
            vec!["*RST", "*CLS"]
        );
        assert_eq!(
            SmuProtocol::emergency_off_commands(SmuFamily::Keithley2600Series),
            vec!["smua.source.output = 0", "smub.source.output = 0"]
        );
        assert_eq!(
            SmuProtocol::emergency_reset_commands(SmuFamily::Keithley2600Series),
            vec!["reset()"]
        );
        assert_eq!(
            SmuProtocol::emergency_off_commands(SmuFamily::Keithley6430),
            vec![":ABOR", ":OUTP OFF"]
        );
        assert_eq!(
            SmuProtocol::electrometer_off_commands(KeithleyElectrometerModel::K487),
            vec!["O0X", "C1X"]
        );
        assert_eq!(
            SmuProtocol::emergency_off_commands(SmuFamily::Keithley237),
            vec!["N0X"]
        );
        assert_eq!(
            SmuProtocol::emergency_reset_commands(SmuFamily::Keithley237),
            vec!["J0X"]
        );
        assert_eq!(
            SmuProtocol::emergency_off_commands(SmuFamily::Hp4142B),
            vec!["CL"]
        );
        assert!(
            SmuProtocol::emergency_reset_commands(SmuFamily::Hp4142B).contains(&"CL".to_string())
        );
    }

    #[test]
    fn smu_set_source_level_command_sets_level_not_nplc_for_every_family() {
        for mode in [SmuSourceMode::Voltage, SmuSourceMode::Current] {
            let setup = SmuChannelSetup {
                channel_id: 1,
                source_mode: mode,
                source_level: 1.25,
                compliance_limit: 0.01,
                sense_mode: SmuSenseMode::TwoWire,
                guard_enabled: false,
                nplc: 1.0,
                pulse_mode: false,
                pulse_width_ms: 0.0,
                line_freq_hz: 60.0,
            };
            for fam in [
                SmuFamily::Keithley2400,
                SmuFamily::Keithley6430,
                SmuFamily::KeithleyElectrometer,
                SmuFamily::Hp4142B,
                SmuFamily::Keithley2600Series,
                SmuFamily::Keithley237,
                SmuFamily::KeysightU2722A,
            ] {
                let step_cmd = SmuProtocol::set_source_level_command(fam, &setup);
                assert!(
                    !step_cmd.to_ascii_uppercase().contains("NPLC"),
                    "{fam:?} ({mode:?}) step command must set source level, not NPLC: {step_cmd}"
                );
                let init_cmds = SmuProtocol::configure_channel_commands(fam, &setup);
                assert_eq!(
                    init_cmds.last().map(String::as_str),
                    Some(step_cmd.as_str()),
                    "{fam:?} ({mode:?}) configure_channel_commands must end with the source-level command"
                );
            }
        }
        let k2400_v = SmuChannelSetup {
            channel_id: 1,
            source_mode: SmuSourceMode::Voltage,
            source_level: 2.5,
            compliance_limit: 0.01,
            sense_mode: SmuSenseMode::TwoWire,
            guard_enabled: false,
            nplc: 1.0,
            pulse_mode: false,
            pulse_width_ms: 0.0,
            line_freq_hz: 60.0,
        };
        assert_eq!(
            SmuProtocol::set_source_level_command(SmuFamily::Keithley2400, &k2400_v),
            ":SOUR:VOLT:LEV 2.500000"
        );
        let k2400_i = SmuChannelSetup {
            source_mode: SmuSourceMode::Current,
            source_level: -1e-3,
            ..k2400_v
        };
        assert_eq!(
            SmuProtocol::set_source_level_command(SmuFamily::Keithley2400, &k2400_i),
            ":SOUR:CURR:LEV -1.000000E-3"
        );
    }

    #[test]
    fn protocol_parsers_reject_overload_nan_inf_and_unprintable_replies() {
        assert!(SmuProtocol::parse_keithley2400_read(
            "9.91E+37,9.91E+37,9.91E+37,9.91E+37,9.91E+37"
        )
        .is_err());
        assert!(SmuProtocol::parse_keithley2400_read("NaN,NaN,NaN,NaN,NaN").is_err());
        assert!(SmuProtocol::parse_keithley2400_read("1e999,1.0E-3,1e3,0.1,0").is_err());
        assert!(SmuProtocol::parse_keithley2400_read("\x01\x02\x07").is_err());
        assert!(SmuProtocol::parse_keithley2400_read("1.0,1.0E-3,1e3,0.1,9.91E+37").is_err());

        assert!(SmuProtocol::parse_keithley26xx_iv("9.91E+37\t1.0").is_err());
        assert!(SmuProtocol::parse_keithley26xx_iv("NaN\t1.0").is_err());
        assert!(SmuProtocol::parse_keithley26xx_iv("1e999\t1.0").is_err());
        assert!(SmuProtocol::parse_keithley26xx_iv("\x01\x02\t1.0").is_err());

        assert!(
            (SmuProtocol::parse_single_scpi_reading("+1.25E-3A").unwrap() - 1.25e-3).abs() < 1e-12
        );
        assert!(
            (SmuProtocol::parse_single_scpi_reading("NAI+2.50E-3").unwrap() - 2.5e-3).abs() < 1e-12
        );
        assert!(SmuProtocol::parse_single_scpi_reading("9.9E37").is_err());
        assert!(SmuProtocol::parse_single_scpi_reading("1.0E").is_err());
        assert!(SmuProtocol::parse_single_scpi_reading("NaN").is_err());
        assert!(SmuProtocol::parse_single_scpi_reading("\x07").is_err());
    }

    #[test]
    fn k2400_conformance_start_state_pulse_limits_and_five_field_read() {
        // 2-element reply must be rejected (never silently assume compliance = false)
        assert!(SmuProtocol::parse_keithley2400_read("+1.000000E+00,+1.000000E-03").is_err());
        // 5-element reply with unmeasured resistance sentinel (+9.91E37) on field 2 is valid
        let (v, i, comp) = SmuProtocol::parse_keithley2400_read(
            "+1.000000E+00,+1.000000E-03,+9.910000E+37,+0.123,+0.0",
        )
        .unwrap();
        assert!((v - 1.0).abs() < 1e-9);
        assert!((i - 1e-3).abs() < 1e-9);
        assert!(!comp);

        // Known start state (*RST, :FORM:ELEM, :SENS:FUNC:CONC, range) + 2430 pulse commands
        let dc_setup = SmuChannelSetup {
            channel_id: 1,
            source_mode: SmuSourceMode::Voltage,
            source_level: 10.0,
            compliance_limit: 0.05,
            sense_mode: SmuSenseMode::FourWireKelvin,
            guard_enabled: false,
            nplc: 1.0,
            pulse_mode: false,
            pulse_width_ms: 1.0,
            line_freq_hz: 60.0,
        };
        let dc_cmds = SmuProtocol::configure_channel_commands(SmuFamily::Keithley2400, &dc_setup);
        assert_eq!(dc_cmds[0], "*RST");
        assert!(dc_cmds
            .iter()
            .any(|c| c == ":FORM:ELEM VOLT,CURR,RES,TIME,STAT"));
        assert!(dc_cmds.iter().any(|c| c == ":SENS:FUNC:CONC ON"));
        assert!(dc_cmds.iter().any(|c| c == ":SOUR:VOLT:RANG:AUTO ON"));
        assert!(!dc_cmds.iter().any(|c| c.contains("SHAP PULS")));

        let pulse_setup = SmuChannelSetup {
            pulse_mode: true,
            pulse_width_ms: 2.5,
            ..dc_setup
        };
        let pulse_cmds =
            SmuProtocol::configure_channel_commands(SmuFamily::Keithley2400, &pulse_setup);
        assert!(pulse_cmds.iter().any(|c| c == ":SOUR:FUNC:SHAP PULS"));
        assert!(pulse_cmds.iter().any(|c| c == ":SOUR:PULS:WIDT 0.002500"));

        // Documented power envelopes (Table 3-1): 2425/2430 = 110 W, 2440 = 66 W
        assert_eq!(Keithley2400Model::K2425.envelope().max_power_w, 110.0);
        assert_eq!(Keithley2400Model::K2430.envelope().max_power_w, 110.0);
        assert_eq!(Keithley2400Model::K2440.envelope().max_power_w, 66.0);
        assert!(Keithley2400Model::K2425
            .envelope()
            .validate_operating_point(105.0, 1.04)
            .is_ok());
        assert!(Keithley2400Model::K2440
            .envelope()
            .validate_operating_point(40.0, 1.6)
            .is_ok());

        // Minimum compliance = 0.1% of active measurement range
        assert!(
            (Keithley2400Model::K2400.min_compliance_limit(SmuSourceMode::Voltage, None) - 1e-9)
                .abs()
                < 1e-15
        );
        assert!(
            (Keithley2400Model::K2425.min_compliance_limit(SmuSourceMode::Voltage, None) - 1e-8)
                .abs()
                < 1e-15
        );
        assert!(
            (Keithley2400Model::K2400.min_compliance_limit(SmuSourceMode::Current, None) - 2e-4)
                .abs()
                < 1e-12
        );
        assert!(
            (Keithley2400Model::K2400.min_compliance_limit(SmuSourceMode::Voltage, Some(0.1))
                - 1e-4)
                .abs()
                < 1e-12
        );
    }
}
