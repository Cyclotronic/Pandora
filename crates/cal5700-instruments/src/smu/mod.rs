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
pub mod sim_dut;

use cal5700_transport::{GpibSession, TransportError, WriteGateMode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Supported SMU instrument families for characterization and VI-Tracer sweeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SmuFamily {
    #[default]
    Keithley2400,
    Hp4142B,
    Keithley2602,
    Keithley2635A,
    Keithley237,
    KeysightU2722A,
}

impl SmuFamily {
    pub const ALL: [Self; 6] = [
        Self::Keithley2400,
        Self::Hp4142B,
        Self::Keithley2602,
        Self::Keithley2635A,
        Self::Keithley237,
        Self::KeysightU2722A,
    ];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Keithley2400 => "Keithley 2400 SourceMeter",
            Self::Hp4142B => "HP / Agilent 4142B Modular DC Source/Monitor",
            Self::Keithley2602 => "Keithley 2602 Dual-Channel System SourceMeter",
            Self::Keithley2635A => "Keithley 2635A Low-Current System SourceMeter",
            Self::Keithley237 => "Keithley 237 High-Voltage SMU (±1100 V / ±100 mA)",
            Self::KeysightU2722A => "Keysight / Agilent U2722A 3-Ch USB Modular SMU",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Keithley2400 => "Keithley 2400",
            Self::Hp4142B => "HP 4142B",
            Self::Keithley2602 => "Keithley 2602",
            Self::Keithley2635A => "Keithley 2635A",
            Self::Keithley237 => "Keithley 237",
            Self::KeysightU2722A => "Keysight U2722A",
        }
    }

    pub const fn dialect(self) -> SmuCommandDialect {
        match self {
            Self::Keithley2400 | Self::KeysightU2722A => SmuCommandDialect::Scpi,
            Self::Hp4142B => SmuCommandDialect::Hp4142Native,
            Self::Keithley2602 | Self::Keithley2635A => SmuCommandDialect::TspLua,
            Self::Keithley237 => SmuCommandDialect::Keithley23xDdc,
        }
    }

    pub const fn default_gpib_pad(self) -> u8 {
        match self {
            Self::Keithley2400 => 24,
            Self::Hp4142B => 17,
            Self::Keithley2602 => 26,
            Self::Keithley2635A => 26,
            Self::Keithley237 => 16,
            Self::KeysightU2722A => 1,
        }
    }

    pub fn default_visa_resource(self) -> &'static str {
        match self {
            Self::Keithley2400 => "GPIB0::24::INSTR",
            Self::Hp4142B => "GPIB0::17::INSTR",
            Self::Keithley2602 => "GPIB0::26::INSTR",
            Self::Keithley2635A => "GPIB0::26::INSTR",
            Self::Keithley237 => "GPIB0::16::INSTR",
            Self::KeysightU2722A => "USB0::0x0957::0x4118::MY00000001::0::INSTR",
        }
    }

    /// Returns co-located offline reference documentation (`operation.md`, `communication.md`, `service.md`).
    pub fn reference_docs(self) -> SmuReferenceDocs {
        match self {
            Self::Keithley2400 => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/keithley2400/operation.md"),
                communication_md: include_str!("docs/keithley2400/communication.md"),
                service_md: include_str!("docs/keithley2400/service.md"),
            },
            Self::Hp4142B => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/hp4142b/operation.md"),
                communication_md: include_str!("docs/hp4142b/communication.md"),
                service_md: include_str!("docs/hp4142b/service.md"),
            },
            Self::Keithley2602 => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/keithley2602/operation.md"),
                communication_md: include_str!("docs/keithley2602/communication.md"),
                service_md: include_str!("docs/keithley2602/service.md"),
            },
            Self::Keithley2635A => SmuReferenceDocs {
                family: self,
                operation_md: include_str!("docs/keithley2635a/operation.md"),
                communication_md: include_str!("docs/keithley2635a/communication.md"),
                service_md: include_str!("docs/keithley2635a/service.md"),
            },
            Self::Keithley237 => SmuReferenceDocs {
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
        }
    }

    /// Default channel specifications for non-modular instruments (or default HP 4142B bench rack).
    pub fn default_channels(self) -> Vec<SmuChannelSpec> {
        match self {
            Self::Keithley2400 => vec![SmuChannelSpec {
                channel_id: 1,
                label: "CH1 (Front/Rear Banana + Guard)".to_string(),
                module_label: "2400 Mainframe SMU".to_string(),
                envelope: SmuEnvelope {
                    max_voltage_v: 210.0,
                    max_current_a: 1.05,
                    max_power_w: 22.0,
                    min_current_resolution_a: 10e-12,
                    four_quadrant: true,
                    supports_4w_kelvin: true,
                    supports_guard: true,
                    supports_triax: false,
                    supports_pulse: false,
                    hv_interlock_threshold_v: None,
                    nplc_min: 0.01,
                    nplc_max: 10.0,
                },
            }],
            Self::Hp4142B => Hp4142SlotConfig::default_rack().active_channels(),
            Self::Keithley2602 => vec![
                SmuChannelSpec {
                    channel_id: 1,
                    label: "SMU A (smua)".to_string(),
                    module_label: "2602 Channel A".to_string(),
                    envelope: SmuEnvelope {
                        max_voltage_v: 40.4,
                        max_current_a: 3.03,
                        max_power_w: 40.4,
                        min_current_resolution_a: 100e-15,
                        four_quadrant: true,
                        supports_4w_kelvin: true,
                        supports_guard: true,
                        supports_triax: false,
                        supports_pulse: true,
                        hv_interlock_threshold_v: None,
                        nplc_min: 0.001,
                        nplc_max: 25.0,
                    },
                },
                SmuChannelSpec {
                    channel_id: 2,
                    label: "SMU B (smub)".to_string(),
                    module_label: "2602 Channel B".to_string(),
                    envelope: SmuEnvelope {
                        max_voltage_v: 40.4,
                        max_current_a: 3.03,
                        max_power_w: 40.4,
                        min_current_resolution_a: 100e-15,
                        four_quadrant: true,
                        supports_4w_kelvin: true,
                        supports_guard: true,
                        supports_triax: false,
                        supports_pulse: true,
                        hv_interlock_threshold_v: None,
                        nplc_min: 0.001,
                        nplc_max: 25.0,
                    },
                },
            ],
            Self::Keithley2635A => vec![SmuChannelSpec {
                channel_id: 1,
                label: "SMU A (smua — Triax Guarded)".to_string(),
                module_label: "2635A Low-Current SMU".to_string(),
                envelope: SmuEnvelope {
                    max_voltage_v: 202.0,
                    max_current_a: 1.515,
                    max_power_w: 30.3,
                    min_current_resolution_a: 1e-15,
                    four_quadrant: true,
                    supports_4w_kelvin: true,
                    supports_guard: true,
                    supports_triax: true,
                    supports_pulse: true,
                    hv_interlock_threshold_v: Some(40.0),
                    nplc_min: 0.001,
                    nplc_max: 25.0,
                },
            }],
            Self::Keithley237 => vec![keithley237::default_channel_spec()],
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
}

impl SmuCommandDialect {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Scpi => "SCPI (IEEE-488.2)",
            Self::Hp4142Native => "HP 4142B Native HP-IB",
            Self::TspLua => "Keithley TSP (Lua)",
            Self::Keithley23xDdc => "Keithley 236/237/238 IEEE-488.1 DDC",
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

/// Deterministic command generator & reply parser for all 5 supported SMU families.
pub struct SmuProtocol;

impl SmuProtocol {
    /// Returns the identification query command for the given family.
    pub const fn idn_command(family: SmuFamily) -> &'static str {
        match family {
            SmuFamily::Keithley2400 | SmuFamily::KeysightU2722A => "*IDN?",
            SmuFamily::Hp4142B => "*IDN?",
            SmuFamily::Keithley2602 | SmuFamily::Keithley2635A => "*IDN?",
            SmuFamily::Keithley237 => "U0X",
        }
    }

    /// Returns the unconditional emergency output-OFF command(s) for the family.
    pub fn emergency_off_commands(family: SmuFamily) -> Vec<String> {
        match family {
            SmuFamily::Keithley2400 => vec![":ABOR".to_string(), ":OUTP OFF".to_string()],
            SmuFamily::Hp4142B => vec!["CL".to_string()],
            SmuFamily::Keithley2602 => vec![
                "smua.source.output = 0".to_string(),
                "smub.source.output = 0".to_string(),
            ],
            SmuFamily::Keithley2635A => {
                vec!["smua.source.output = 0".to_string()]
            }
            SmuFamily::Keithley237 => vec!["N0X".to_string()],
            SmuFamily::KeysightU2722A => vec!["OUTP OFF, (@1:3)".to_string()],
        }
    }

    /// Returns the dialect-specific post-`clear()` GPIB reset command(s) for Reset All.
    pub fn emergency_reset_commands(family: SmuFamily) -> Vec<String> {
        match family {
            SmuFamily::Keithley2400 => vec!["*RST".to_string(), "*CLS".to_string()],
            SmuFamily::KeysightU2722A => vec!["*RST".to_string(), "*CLS".to_string()],
            SmuFamily::Keithley2602 | SmuFamily::Keithley2635A => vec!["reset()".to_string()],
            SmuFamily::Keithley237 => vec!["J0X".to_string()],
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
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    /// Generates the OEM-accurate command sequence to configure a channel before output enable.
    pub fn configure_channel_commands(family: SmuFamily, cfg: &SmuChannelSetup) -> Vec<String> {
        let mut cmds = Vec::new();
        match family {
            SmuFamily::Keithley2400 => {
                let rsen = if cfg.sense_mode == SmuSenseMode::FourWireKelvin {
                    "ON"
                } else {
                    "OFF"
                };
                cmds.push(format!(":SYST:RSEN {rsen}"));
                match cfg.source_mode {
                    SmuSourceMode::Voltage => {
                        cmds.push(":SOUR:FUNC VOLT".to_string());
                        cmds.push(":SOUR:VOLT:MODE FIXED".to_string());
                        cmds.push(format!(":SOUR:VOLT:LEV {:.6}", cfg.source_level));
                        cmds.push(":SENS:FUNC \"CURR\"".to_string());
                        cmds.push(format!(
                            ":SENS:CURR:PROT {:.6E}",
                            cfg.compliance_limit.abs()
                        ));
                        cmds.push(format!(":SENS:CURR:NPLC {:.3}", cfg.nplc.clamp(0.01, 10.0)));
                    }
                    SmuSourceMode::Current => {
                        cmds.push(":SOUR:FUNC CURR".to_string());
                        cmds.push(":SOUR:CURR:MODE FIXED".to_string());
                        cmds.push(format!(":SOUR:CURR:LEV {:.6E}", cfg.source_level));
                        cmds.push(":SENS:FUNC \"VOLT\"".to_string());
                        cmds.push(format!(":SENS:VOLT:PROT {:.4}", cfg.compliance_limit.abs()));
                        cmds.push(format!(":SENS:VOLT:NPLC {:.3}", cfg.nplc.clamp(0.01, 10.0)));
                    }
                }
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
            SmuFamily::Keithley2602 | SmuFamily::Keithley2635A => {
                let smu = if cfg.channel_id == 2 && family == SmuFamily::Keithley2602 {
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
            SmuFamily::Keithley237 => {
                cmds.extend(keithley237::build_dc_step_commands(cfg));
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
                        cmds.push(format!("SOUR:VOLT {:.6}, (@{ch})", cfg.source_level));
                        cmds.push(format!(
                            "SENS:CURR:NPLC {:.2}, (@{ch})",
                            cfg.nplc.clamp(0.1, 255.0)
                        ));
                    }
                    SmuSourceMode::Current => {
                        cmds.push(format!("SOUR:CURR:RANG R120mA, (@{ch})"));
                        cmds.push(format!(
                            "SOUR:VOLT:LIM {:.4}, (@{ch})",
                            cfg.compliance_limit.abs()
                        ));
                        cmds.push(format!("SOUR:CURR {:.6E}, (@{ch})", cfg.source_level));
                        cmds.push(format!(
                            "SENS:VOLT:NPLC {:.2}, (@{ch})",
                            cfg.nplc.clamp(0.1, 255.0)
                        ));
                    }
                }
            }
        }
        cmds
    }

    /// Returns the output-enable command for a channel.
    pub fn output_on_command(family: SmuFamily, channel_id: u8) -> String {
        match family {
            SmuFamily::Keithley2400 => ":OUTP ON".to_string(),
            SmuFamily::Hp4142B => format!("CN {channel_id}"),
            SmuFamily::Keithley2602 => {
                if channel_id == 2 {
                    "smub.source.output = smub.OUTPUT_ON".to_string()
                } else {
                    "smua.source.output = smua.OUTPUT_ON".to_string()
                }
            }
            SmuFamily::Keithley2635A => "smua.source.output = smua.OUTPUT_ON".to_string(),
            SmuFamily::Keithley237 => "N1X".to_string(),
            SmuFamily::KeysightU2722A => format!("OUTP ON, (@{})", channel_id.clamp(1, 3)),
        }
    }

    /// Returns the spot V/I measurement query for a channel.
    pub fn measure_iv_query(family: SmuFamily, channel_id: u8) -> String {
        match family {
            SmuFamily::Keithley2400 => ":READ?".to_string(),
            SmuFamily::Hp4142B => "XE".to_string(),
            SmuFamily::Keithley2602 => {
                if channel_id == 2 {
                    "print(smub.measure.iv())".to_string()
                } else {
                    "print(smua.measure.iv())".to_string()
                }
            }
            SmuFamily::Keithley2635A => "print(smua.measure.iv())".to_string(),
            SmuFamily::Keithley237 => "H0X".to_string(),
            SmuFamily::KeysightU2722A => format!("MEAS:CURR? (@{})", channel_id.clamp(1, 3)),
        }
    }

    /// Parses a Keithley 2400 `:READ?` 5-field CSV reply (`V,I,R,T,STAT`) into `(voltage, current, compliance_hit)`.
    pub fn parse_keithley2400_read(reply: &str) -> Result<(f64, f64, bool), String> {
        let parts: Vec<&str> = reply.trim().split(',').collect();
        if parts.len() < 2 {
            return Err(format!("Unexpected Keithley 2400 :READ? reply: {reply:?}"));
        }
        let v = parts[0]
            .trim()
            .parse::<f64>()
            .map_err(|e| format!("Invalid K2400 voltage: {e}"))?;
        let i = parts[1]
            .trim()
            .parse::<f64>()
            .map_err(|e| format!("Invalid K2400 current: {e}"))?;
        // Bit 3 (0x08) in status word indicates real compliance hit on Keithley 2400.
        let compliance = parts
            .get(4)
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map(|bits| ((bits as u64) & 0x08) != 0)
            .unwrap_or(false);
        Ok((v, i, compliance))
    }

    /// Parses a Keithley 26xx `print(smua.measure.iv())` tab/whitespace-separated `I  V` reply.
    pub fn parse_keithley26xx_iv(reply: &str) -> Result<(f64, f64), String> {
        let nums: Vec<f64> = reply
            .split_whitespace()
            .filter_map(|t| t.parse::<f64>().ok())
            .collect();
        if nums.len() < 2 {
            return Err(format!("Unexpected Keithley 26xx iv() reply: {reply:?}"));
        }
        // `smua.measure.iv()` returns (current, voltage).
        Ok((nums[1], nums[0]))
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
            SmuProtocol::emergency_off_commands(SmuFamily::Keithley2602),
            vec!["smua.source.output = 0", "smub.source.output = 0"]
        );
        assert_eq!(
            SmuProtocol::emergency_reset_commands(SmuFamily::Keithley2602),
            vec!["reset()"]
        );
        assert_eq!(
            SmuProtocol::emergency_off_commands(SmuFamily::Keithley2635A),
            vec!["smua.source.output = 0"]
        );
        assert_eq!(
            SmuProtocol::emergency_reset_commands(SmuFamily::Keithley2635A),
            vec!["reset()"]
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
}
