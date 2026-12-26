//! Flexible multi-model and multi-instrument configurations for Pandora Parametric Analyzer (PPA):
//! - **Keithley 2400 Series** (2400, 2401, 2410, 2420, 2425, 2430, 2440, 2450, 2460, 2461, 2470)
//!   with support for multiple instruments in a single bench setup.
//! - **Keithley 2600 Series** (single-channel 2601A/B, 2611A/B, 2635A/B, 2651A, 2657A and
//!   dual-channel 2602A/B, 2604B, 2612A/B, 2614B, 2636A/B) with multi-instrument TSP-Link nodes.
//! - **Keithley Electrometers & Picoammeters** (6517, 6517A, 6517B, 6485, 6487, and legacy 487).
//! - **Keithley 6430 Sub-Femtoamp Remote SourceMeter** (Mainframe-Only and Mainframe + PreAmp).
//! - **External Delta-Mode Detectors** (Keithley 2182A Nanovoltmeter, HP 3458A, Keithley 2001/2002,
//!   Generic SCPI Voltmeter).

use crate::smu::{SmuChannelSpec, SmuCommandDialect, SmuEnvelope};
use serde::{Deserialize, Serialize};

/// Specific model variants within the Keithley 2400 Series SourceMeter family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2400Model {
    #[default]
    K2400,
    K2400Lv,
    K2401,
    K2410,
    K2420,
    K2425,
    K2430,
    K2440,
    K2450,
    K2460,
    K2461,
    K2470,
}

impl Keithley2400Model {
    pub const ALL: [Self; 12] = [
        Self::K2400,
        Self::K2400Lv,
        Self::K2401,
        Self::K2410,
        Self::K2420,
        Self::K2425,
        Self::K2430,
        Self::K2440,
        Self::K2450,
        Self::K2460,
        Self::K2461,
        Self::K2470,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::K2400 => "2400 (±210 V / ±1.05 A, 22 W)",
            Self::K2400Lv => "2400-LV (±21 V / ±1.05 A, 22 W)",
            Self::K2401 => "2401 LV (±21 V / ±1.05 A, 22 W)",
            Self::K2410 => "2410 HV (±1100 V / ±1.05 A, 22 W)",
            Self::K2420 => "2420 HC (±63 V / ±3.15 A, 66 W)",
            Self::K2425 => "2425 (±105 V / ±3.15 A, 110 W)",
            Self::K2430 => "2430 Pulse (±105 V / ±3.15 A DC / 10.5 A Pulse)",
            Self::K2440 => "2440 5A (±42 V / ±5.25 A, 66 W)",
            Self::K2450 => "2450 Touch (±210 V / ±1.05 A, 10 fA)",
            Self::K2460 => "2460 HC Touch (±105 V / ±7.35 A, 100 W)",
            Self::K2461 => "2461 Pulse Touch (±105 V / ±7.35 A DC / 10.5 A Pulse)",
            Self::K2470 => "2470 HV Touch (±1100 V / ±1.05 A, 10 fA)",
        }
    }

    pub const fn short_code(self) -> &'static str {
        match self {
            Self::K2400 => "2400",
            Self::K2400Lv => "2400-LV",
            Self::K2401 => "2401",
            Self::K2410 => "2410",
            Self::K2420 => "2420",
            Self::K2425 => "2425",
            Self::K2430 => "2430",
            Self::K2440 => "2440",
            Self::K2450 => "2450",
            Self::K2460 => "2460",
            Self::K2461 => "2461",
            Self::K2470 => "2470",
        }
    }

    pub const fn envelope(self) -> SmuEnvelope {
        match self {
            Self::K2400 => SmuEnvelope {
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
            Self::K2400Lv | Self::K2401 => SmuEnvelope {
                max_voltage_v: 21.0,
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
            Self::K2410 => SmuEnvelope {
                max_voltage_v: 1100.0,
                max_current_a: 1.05,
                max_power_w: 22.0,
                min_current_resolution_a: 10e-12,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: false,
                supports_pulse: false,
                hv_interlock_threshold_v: Some(40.0),
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::K2420 => SmuEnvelope {
                max_voltage_v: 63.0,
                max_current_a: 3.15,
                max_power_w: 66.0,
                min_current_resolution_a: 100e-12,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: false,
                supports_pulse: false,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::K2425 => SmuEnvelope {
                max_voltage_v: 105.0,
                max_current_a: 3.15,
                max_power_w: 110.0,
                min_current_resolution_a: 100e-12,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: false,
                supports_pulse: false,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::K2430 => SmuEnvelope {
                max_voltage_v: 105.0,
                max_current_a: 3.15,
                max_power_w: 110.0,
                min_current_resolution_a: 100e-12,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: false,
                supports_pulse: true,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::K2440 => SmuEnvelope {
                max_voltage_v: 42.0,
                max_current_a: 5.25,
                max_power_w: 66.0,
                min_current_resolution_a: 100e-12,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: false,
                supports_pulse: false,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::K2450 => SmuEnvelope {
                max_voltage_v: 210.0,
                max_current_a: 1.05,
                max_power_w: 22.0,
                min_current_resolution_a: 10e-15,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: Some(42.0),
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::K2460 => SmuEnvelope {
                max_voltage_v: 105.0,
                max_current_a: 7.35,
                max_power_w: 100.0,
                min_current_resolution_a: 1e-12,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: false,
                supports_pulse: false,
                hv_interlock_threshold_v: Some(42.0),
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::K2461 => SmuEnvelope {
                max_voltage_v: 105.0,
                max_current_a: 7.35,
                max_power_w: 100.0,
                min_current_resolution_a: 1e-12,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: false,
                supports_pulse: true,
                hv_interlock_threshold_v: Some(42.0),
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::K2470 => SmuEnvelope {
                max_voltage_v: 1100.0,
                max_current_a: 1.05,
                max_power_w: 22.0,
                min_current_resolution_a: 10e-15,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: Some(42.0),
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
        }
    }

    /// Returns the minimum documented measurement range (in Amps for Force V / Measure I,
    /// or Volts for Force I / Measure V) for this model.
    pub const fn min_measure_range(self, source_mode: crate::smu::SmuSourceMode) -> f64 {
        match source_mode {
            crate::smu::SmuSourceMode::Current => 0.2, // 200 mV lowest voltage measurement range
            crate::smu::SmuSourceMode::Voltage => match self {
                Self::K2450 | Self::K2470 => 10e-9, // 10 nA lowest current range
                Self::K2420 | Self::K2425 | Self::K2430 | Self::K2440 => 10e-6, // 10 uA lowest current range
                Self::K2400
                | Self::K2400Lv
                | Self::K2401
                | Self::K2410
                | Self::K2460
                | Self::K2461 => {
                    1e-6 // 1 uA lowest current range
                }
            },
        }
    }

    /// Returns the minimum valid compliance limit (0.1% of the active measurement range,
    /// or 0.1% of the model's lowest measurement range when autoranging; Series 2400 User's Manual p. 18-68).
    pub fn min_compliance_limit(
        self,
        source_mode: crate::smu::SmuSourceMode,
        fixed_measure_range: Option<f64>,
    ) -> f64 {
        let min_hw_range = self.min_measure_range(source_mode);
        let active_range = fixed_measure_range
            .filter(|r| r.is_finite() && *r > 0.0)
            .map(|r| r.max(min_hw_range))
            .unwrap_or(min_hw_range);
        0.001 * active_range
    }

    /// Best-effort model auto-detection from a `*IDN?` string.
    pub fn detect_from_idn(idn: &str) -> Option<Self> {
        let u = idn.to_ascii_uppercase();
        for (tok, m) in [
            ("2470", Self::K2470),
            ("2461", Self::K2461),
            ("2460", Self::K2460),
            ("2450", Self::K2450),
            ("2440", Self::K2440),
            ("2430", Self::K2430),
            ("2425", Self::K2425),
            ("2420", Self::K2420),
            ("2410", Self::K2410),
            ("2401", Self::K2401),
            ("2400-LV", Self::K2400Lv),
            ("2400LV", Self::K2400Lv),
            ("2400", Self::K2400),
        ] {
            if u.contains(tok) {
                return Some(m);
            }
        }
        None
    }
}

/// One instrument unit inside a multi-unit Keithley 2400 Series bench stack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley2400UnitConfig {
    pub unit_index: u8,
    pub model: Keithley2400Model,
    pub gpib_pad: u8,
}

/// Multi-instrument Keithley 2400 Series configuration (1..=4 SourceMeters on the bench).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley2400SeriesConfig {
    pub units: Vec<Keithley2400UnitConfig>,
}

impl Default for Keithley2400SeriesConfig {
    fn default() -> Self {
        Self {
            units: vec![Keithley2400UnitConfig {
                unit_index: 1,
                model: Keithley2400Model::K2400,
                gpib_pad: 24,
            }],
        }
    }
}

impl Keithley2400SeriesConfig {
    pub fn active_channels(&self) -> Vec<SmuChannelSpec> {
        let units = if self.units.is_empty() {
            Self::default().units
        } else {
            self.units.clone()
        };
        units
            .iter()
            .enumerate()
            .map(|(i, u)| {
                let ch = (i + 1) as u8;
                SmuChannelSpec {
                    channel_id: ch,
                    label: format!(
                        "Unit {ch} — Keithley {} (PAD {})",
                        u.model.short_code(),
                        u.gpib_pad
                    ),
                    module_label: format!("Keithley {} SMU", u.model.short_code()),
                    envelope: u.model.envelope(),
                }
            })
            .collect()
    }
}

/// Specific model variants within the Keithley 2600 Series (single-channel and dual-channel TSP).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2600Model {
    K2601AB,
    #[default]
    K2602AB,
    K2604B,
    K2611AB,
    K2612AB,
    K2614B,
    K2635AB,
    K2636AB,
    K2651A,
    K2657A,
}

impl Keithley2600Model {
    pub const ALL: [Self; 10] = [
        Self::K2601AB,
        Self::K2602AB,
        Self::K2604B,
        Self::K2611AB,
        Self::K2612AB,
        Self::K2614B,
        Self::K2635AB,
        Self::K2636AB,
        Self::K2651A,
        Self::K2657A,
    ];

    pub const fn channel_count(self) -> u8 {
        match self {
            Self::K2601AB | Self::K2611AB | Self::K2635AB | Self::K2651A | Self::K2657A => 1,
            Self::K2602AB | Self::K2604B | Self::K2612AB | Self::K2614B | Self::K2636AB => 2,
        }
    }

    pub const fn short_code(self) -> &'static str {
        match self {
            Self::K2601AB => "2601A/B",
            Self::K2602AB => "2602A/B",
            Self::K2604B => "2604B",
            Self::K2611AB => "2611A/B",
            Self::K2612AB => "2612A/B",
            Self::K2614B => "2614B",
            Self::K2635AB => "2635A/B",
            Self::K2636AB => "2636A/B",
            Self::K2651A => "2651A",
            Self::K2657A => "2657A",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::K2601AB => "2601A/B (1-Ch, ±40.4 V / ±3.03 A, 40.4 W)",
            Self::K2602AB => "2602A/B (2-Ch, ±40.4 V / ±3.03 A, 40.4 W/ch)",
            Self::K2604B => "2604B (2-Ch, ±40.4 V / ±3.03 A, 40.4 W/ch)",
            Self::K2611AB => "2611A/B (1-Ch, ±202 V / ±1.515 A, 30.3 W)",
            Self::K2612AB => "2612A/B (2-Ch, ±202 V / ±1.515 A, 30.3 W/ch)",
            Self::K2614B => "2614B (2-Ch, ±202 V / ±1.515 A, 30.3 W/ch)",
            Self::K2635AB => "2635A/B (1-Ch Low-I, ±202 V / ±1.515 A, 1 fA Triax)",
            Self::K2636AB => "2636A/B (2-Ch Low-I, ±202 V / ±1.515 A, 1 fA Triax)",
            Self::K2651A => "2651A (1-Ch High-Power, ±40.4 V / ±20 A DC / 50 A Pulse)",
            Self::K2657A => "2657A (1-Ch High-Voltage, ±3030 V / ±120 mA, 1 fA Triax)",
        }
    }

    pub const fn envelope(self) -> SmuEnvelope {
        match self {
            Self::K2601AB | Self::K2602AB | Self::K2604B => SmuEnvelope {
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
            Self::K2611AB | Self::K2612AB | Self::K2614B => SmuEnvelope {
                max_voltage_v: 202.0,
                max_current_a: 1.515,
                max_power_w: 30.3,
                min_current_resolution_a: 100e-15,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: false,
                supports_pulse: true,
                hv_interlock_threshold_v: Some(40.0),
                nplc_min: 0.001,
                nplc_max: 25.0,
            },
            Self::K2635AB | Self::K2636AB => SmuEnvelope {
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
            Self::K2651A => SmuEnvelope {
                max_voltage_v: 40.4,
                max_current_a: 20.0,
                max_power_w: 200.0,
                min_current_resolution_a: 100e-12,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: false,
                supports_pulse: true,
                hv_interlock_threshold_v: None,
                nplc_min: 0.001,
                nplc_max: 25.0,
            },
            Self::K2657A => SmuEnvelope {
                max_voltage_v: 3030.0,
                max_current_a: 0.120,
                max_power_w: 180.0,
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
        }
    }

    pub fn detect_from_idn(idn: &str) -> Option<Self> {
        let u = idn.to_ascii_uppercase();
        for (tok, m) in [
            ("2657", Self::K2657A),
            ("2651", Self::K2651A),
            ("2636", Self::K2636AB),
            ("2635", Self::K2635AB),
            ("2614", Self::K2614B),
            ("2612", Self::K2612AB),
            ("2611", Self::K2611AB),
            ("2604", Self::K2604B),
            ("2602", Self::K2602AB),
            ("2601", Self::K2601AB),
        ] {
            if u.contains(tok) {
                return Some(m);
            }
        }
        None
    }
}

/// One TSP-Link node / instrument inside a Keithley 2600 Series bench configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley2600NodeConfig {
    pub node_id: u8,
    pub model: Keithley2600Model,
    pub gpib_pad: u8,
}

/// Multi-instrument Keithley 2600 Series configuration (1..=4 TSP nodes, up to 8 SMU channels).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley2600SeriesConfig {
    pub nodes: Vec<Keithley2600NodeConfig>,
}

impl Default for Keithley2600SeriesConfig {
    fn default() -> Self {
        Self {
            nodes: vec![Keithley2600NodeConfig {
                node_id: 1,
                model: Keithley2600Model::K2602AB,
                gpib_pad: 26,
            }],
        }
    }
}

impl Keithley2600SeriesConfig {
    /// Expands all configured 2600-series nodes into addressable logical channels (`CH1..CH8`).
    pub fn active_channels(&self) -> Vec<SmuChannelSpec> {
        let nodes = if self.nodes.is_empty() {
            Self::default().nodes
        } else {
            self.nodes.clone()
        };
        let multi = nodes.len() > 1;
        let mut out = Vec::new();
        let mut ch_id = 1u8;
        for n in &nodes {
            let env = n.model.envelope();
            let prefix = if multi {
                format!("node[{}].", n.node_id)
            } else {
                String::new()
            };
            out.push(SmuChannelSpec {
                channel_id: ch_id,
                label: format!("{}smua — Keithley {}", prefix, n.model.short_code()),
                module_label: format!("Keithley {} ({}smua)", n.model.short_code(), prefix),
                envelope: env,
            });
            ch_id += 1;
            if n.model.channel_count() == 2 && ch_id <= 8 {
                out.push(SmuChannelSpec {
                    channel_id: ch_id,
                    label: format!("{}smub — Keithley {}", prefix, n.model.short_code()),
                    module_label: format!("Keithley {} ({}smub)", n.model.short_code(), prefix),
                    envelope: env,
                });
                ch_id += 1;
            }
            if ch_id > 8 {
                break;
            }
        }
        out
    }

    /// Returns the TSP Lua channel reference (e.g. `"smua"`, `"smub"`, `"node[2].smua"`) for a logical channel ID.
    pub fn tsp_channel_expr(&self, channel_id: u8) -> String {
        let nodes = if self.nodes.is_empty() {
            Self::default().nodes
        } else {
            self.nodes.clone()
        };
        let multi = nodes.len() > 1;
        let mut cur = 1u8;
        for n in &nodes {
            let prefix = if multi {
                format!("node[{}].", n.node_id)
            } else {
                String::new()
            };
            if cur == channel_id {
                return format!("{prefix}smua");
            }
            cur += 1;
            if n.model.channel_count() == 2 {
                if cur == channel_id {
                    return format!("{prefix}smub");
                }
                cur += 1;
            }
        }
        "smua".to_string()
    }

    /// Returns all TSP channel expressions for emergency-off across every configured node/channel.
    pub fn all_tsp_channel_exprs(&self) -> Vec<String> {
        let nodes = if self.nodes.is_empty() {
            Self::default().nodes
        } else {
            self.nodes.clone()
        };
        let multi = nodes.len() > 1;
        let mut out = Vec::new();
        for n in &nodes {
            let prefix = if multi {
                format!("node[{}].", n.node_id)
            } else {
                String::new()
            };
            out.push(format!("{prefix}smua"));
            if n.model.channel_count() == 2 {
                out.push(format!("{prefix}smub"));
            }
        }
        out
    }
}

/// Supported Keithley Electrometer & Picoammeter models (6517 series, 6485, 6487, legacy 487).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KeithleyElectrometerModel {
    #[default]
    K6517B,
    K6517A,
    K6517,
    K6487,
    K6485,
    K487,
}

impl KeithleyElectrometerModel {
    pub const ALL: [Self; 6] = [
        Self::K6517B,
        Self::K6517A,
        Self::K6517,
        Self::K6487,
        Self::K6485,
        Self::K487,
    ];

    pub const fn short_code(self) -> &'static str {
        match self {
            Self::K6517B => "6517B",
            Self::K6517A => "6517A",
            Self::K6517 => "6517",
            Self::K6487 => "6487",
            Self::K6485 => "6485",
            Self::K487 => "487",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::K6517B => "6517B Electrometer (±1000 V V-Src, 10 aA, SCPI)",
            Self::K6517A => "6517A Electrometer (±1000 V V-Src, 10 aA, SCPI)",
            Self::K6517 => "6517 Electrometer (±1000 V V-Src, 10 aA, SCPI)",
            Self::K6487 => "6487 Picoammeter / V-Source (±505 V, 10 fA, SCPI)",
            Self::K6485 => "6485 Picoammeter (Measure-Only, 10 fA, SCPI)",
            Self::K487 => "487 Picoammeter / V-Source (±505 V, 10 fA, DDC)",
        }
    }

    pub const fn has_internal_vsource(self) -> bool {
        !matches!(self, Self::K6485)
    }

    pub const fn dialect(self) -> SmuCommandDialect {
        match self {
            Self::K487 => SmuCommandDialect::Keithley487Ddc,
            _ => SmuCommandDialect::Scpi,
        }
    }

    pub const fn default_gpib_pad(self) -> u8 {
        match self {
            Self::K6517B | Self::K6517A | Self::K6517 => 27,
            Self::K6487 | Self::K6485 => 14,
            Self::K487 => 22,
        }
    }

    pub const fn envelope(self) -> SmuEnvelope {
        match self {
            Self::K6517B | Self::K6517A | Self::K6517 => SmuEnvelope {
                max_voltage_v: 1000.0,
                max_current_a: 0.010,
                max_power_w: 1.0,
                min_current_resolution_a: 10e-18,
                four_quadrant: false,
                supports_4w_kelvin: false,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: Some(40.0),
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::K6487 => SmuEnvelope {
                max_voltage_v: 505.0,
                max_current_a: 0.025,
                max_power_w: 1.25,
                min_current_resolution_a: 10e-15,
                four_quadrant: false,
                supports_4w_kelvin: false,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: Some(40.0),
                nplc_min: 0.01,
                nplc_max: 60.0,
            },
            Self::K6485 => SmuEnvelope {
                max_voltage_v: 0.0,
                max_current_a: 0.020,
                max_power_w: 0.0,
                min_current_resolution_a: 10e-15,
                four_quadrant: false,
                supports_4w_kelvin: false,
                supports_guard: false,
                supports_triax: false,
                supports_pulse: false,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 60.0,
            },
            Self::K487 => SmuEnvelope {
                max_voltage_v: 505.0,
                max_current_a: 0.025,
                max_power_w: 1.25,
                min_current_resolution_a: 10e-15,
                four_quadrant: false,
                supports_4w_kelvin: false,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: Some(40.0),
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
        }
    }

    pub fn channel_spec(self) -> SmuChannelSpec {
        SmuChannelSpec {
            channel_id: 1,
            label: format!("CH1 — Keithley {}", self.short_code()),
            module_label: self.label().to_string(),
            envelope: self.envelope(),
        }
    }
}

/// Hardware configuration option for the Keithley 6430 Sub-Femtoamp Remote SourceMeter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Keithley6430Option {
    MainframeOnly,
    #[default]
    MainframeWithPreAmp,
}

impl Keithley6430Option {
    pub const ALL: [Self; 2] = [Self::MainframeOnly, Self::MainframeWithPreAmp];

    pub const fn label(self) -> &'static str {
        match self {
            Self::MainframeOnly => "6430 Mainframe Only (±210 V / ±105 mA, 10 pA res)",
            Self::MainframeWithPreAmp => {
                "6430 Mainframe + Remote PreAmp (±210 V / ±105 mA, 10 aA / 1 pA range)"
            }
        }
    }

    pub const fn envelope(self) -> SmuEnvelope {
        match self {
            Self::MainframeOnly => SmuEnvelope {
                max_voltage_v: 210.0,
                max_current_a: 0.105,
                max_power_w: 2.2,
                min_current_resolution_a: 10e-12,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
            Self::MainframeWithPreAmp => SmuEnvelope {
                max_voltage_v: 210.0,
                max_current_a: 0.105,
                max_power_w: 2.2,
                min_current_resolution_a: 10e-18,
                four_quadrant: true,
                supports_4w_kelvin: true,
                supports_guard: true,
                supports_triax: true,
                supports_pulse: false,
                hv_interlock_threshold_v: None,
                nplc_min: 0.01,
                nplc_max: 10.0,
            },
        }
    }

    pub fn channel_spec(self) -> SmuChannelSpec {
        SmuChannelSpec {
            channel_id: 1,
            label: match self {
                Self::MainframeOnly => "CH1 — Keithley 6430 (Mainframe)".to_string(),
                Self::MainframeWithPreAmp => "CH1 — Keithley 6430 (Mainframe + PreAmp)".to_string(),
            },
            module_label: self.label().to_string(),
            envelope: self.envelope(),
        }
    }
}

/// External nanovoltmeter / precision DMM detector supported by PPA (both for Delta-Mode
/// low-resistance sweeps and for standalone / zero-SMU Datalogger mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DeltaDetectorKind {
    #[default]
    Keithley2182A,
    Hp3458A,
    Fluke8508A,
    Datron1281,
    Datron1271,
    Datron4950,
    Keithley2001Or2002,
    KeithleyDmm6500,
    Keithley182,
    Hp34420A,
    Fluke5790A,
    GenericScpiVoltmeter,
}

impl DeltaDetectorKind {
    pub const ALL: [Self; 12] = [
        Self::Keithley2182A,
        Self::Hp3458A,
        Self::Fluke8508A,
        Self::Datron1281,
        Self::Datron1271,
        Self::Datron4950,
        Self::Keithley2001Or2002,
        Self::KeithleyDmm6500,
        Self::Keithley182,
        Self::Hp34420A,
        Self::Fluke5790A,
        Self::GenericScpiVoltmeter,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Keithley2182A => "Keithley 2182 / 2182A Nanovoltmeter (1 nV res)",
            Self::Hp3458A => "HP / Agilent / Keysight 3458A 8.5-Digit DMM",
            Self::Fluke8508A => "Fluke 8508A 8.5-Digit Reference Multimeter",
            Self::Datron1281 => "Datron / Wavetek 1281 8.5-Digit DMM",
            Self::Datron1271 => "Datron / Wavetek 1271 8.5-Digit DMM",
            Self::Datron4950 => "Datron / Wavetek 4950 Multi-Function Transfer Standard",
            Self::Keithley2001Or2002 => "Keithley 2001 / 2002 7.5/8.5-Digit Precision DMM",
            Self::KeithleyDmm6500 => "Keithley / Tektronix DMM6500 6.5-Digit Touchscreen DMM",
            Self::Keithley182 => "Keithley 182 Sensitive Digital Voltmeter (1 nV res)",
            Self::Hp34420A => "HP / Agilent 34420A 7.5-Digit NanoVolt / Micro-Ohm Meter",
            Self::Fluke5790A => "Fluke 5790A / 5790B AC Measurement Standard",
            Self::GenericScpiVoltmeter => "Generic SCPI DC Voltmeter / DMM",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Keithley2182A => "Keithley 2182A",
            Self::Hp3458A => "HP 3458A",
            Self::Fluke8508A => "Fluke 8508A",
            Self::Datron1281 => "Datron 1281",
            Self::Datron1271 => "Datron 1271",
            Self::Datron4950 => "Datron 4950",
            Self::Keithley2001Or2002 => "Keithley 2001/2002",
            Self::KeithleyDmm6500 => "Keithley DMM6500",
            Self::Keithley182 => "Keithley 182",
            Self::Hp34420A => "HP 34420A",
            Self::Fluke5790A => "Fluke 5790A",
            Self::GenericScpiVoltmeter => "SCPI DMM",
        }
    }

    pub const fn default_gpib_pad(self) -> u8 {
        match self {
            Self::Keithley2182A => 7,
            Self::Hp3458A => 22,
            Self::Fluke8508A => 16,
            Self::Datron1281 => 16,
            Self::Datron1271 => 16,
            Self::Datron4950 => 16,
            Self::Keithley2001Or2002 => 16,
            Self::KeithleyDmm6500 => 16,
            Self::Keithley182 => 7,
            Self::Hp34420A => 23,
            Self::Fluke5790A => 6,
            Self::GenericScpiVoltmeter => 20,
        }
    }

    pub const fn idn_command(self) -> &'static str {
        match self {
            Self::Hp3458A => "ID?",
            Self::Keithley182 => "U0X",
            _ => "*IDN?",
        }
    }

    /// Generates initialization commands for the external nanovoltmeter / DMM before a Delta-Mode sweep.
    pub fn init_commands(self, channel: u8, nplc: f64) -> Vec<String> {
        let ch = channel.clamp(1, 2);
        let n = nplc.clamp(0.01, 50.0);
        match self {
            Self::Keithley2182A => vec![
                ":SENS:FUNC 'VOLT'".to_string(),
                format!(":SENS:CHAN {ch}"),
                format!(":SENS:VOLT:CHAN{ch}:NPLC {n:.3}"),
                ":SENS:VOLT:CHAN1:RANG:AUTO ON".to_string(),
                ":INIT:CONT OFF".to_string(),
            ],
            Self::Hp3458A => vec![
                "END ALWAYS".to_string(),
                "DCV AUTO".to_string(),
                format!("NPLC {n:.3}"),
                "TARM HOLD".to_string(),
            ],
            Self::Fluke8508A => vec![
                "DCV AUTO,RESL7,FAST_OFF".to_string(),
                "TRG_SRCE EXT".to_string(),
            ],
            Self::Datron1281 | Self::Datron1271 | Self::Datron4950 => {
                vec!["DCV AUTO,RESL7".to_string(), "TRG_SRCE EXT".to_string()]
            }
            Self::Keithley2001Or2002 => vec![
                ":SENS:FUNC 'VOLT:DC'".to_string(),
                format!(":SENS:VOLT:DC:NPLC {n:.3}"),
                ":SENS:VOLT:DC:RANG:AUTO ON".to_string(),
            ],
            Self::KeithleyDmm6500 => vec![
                ":SENS:FUNC \"VOLT:DC\"".to_string(),
                format!(":SENS:VOLT:DC:NPLC {:.4}", n.clamp(0.0005, 15.0)),
                ":SENS:VOLT:DC:RANG:AUTO ON".to_string(),
                ":SENS:VOLT:DC:AZER ON".to_string(),
                ":SENS:VOLT:DC:INP AUTO".to_string(),
            ],
            Self::Keithley182 => vec!["R0S2N1X".to_string()],
            Self::Hp34420A => vec![
                ":CONF:VOLT:DC AUTO".to_string(),
                format!(":SENS:VOLT:DC:NPLC {:.3}", n.clamp(0.02, 200.0)),
                format!(":ROUT:TERM FRON{ch}"),
            ],
            Self::Fluke5790A => vec!["INPUT INPUT1".to_string(), "RANGE AUTO".to_string()],
            Self::GenericScpiVoltmeter => vec![":CONF:VOLT:DC AUTO".to_string()],
        }
    }

    /// Single triggered voltage reading query for the external detector.
    pub const fn measure_voltage_query(self) -> &'static str {
        match self {
            Self::Keithley2182A
            | Self::Keithley2001Or2002
            | Self::KeithleyDmm6500
            | Self::Hp34420A => ":READ?",
            Self::Hp3458A => "TARM SGL",
            Self::Fluke8508A | Self::Datron1281 | Self::Datron1271 | Self::Datron4950 => "X?",
            Self::Keithley182 => "X",
            Self::Fluke5790A => "VAL?",
            Self::GenericScpiVoltmeter => ":MEAS:VOLT:DC?",
        }
    }

    /// Parses a floating-point DC voltage reading from the detector reply.
    ///
    /// Rejects empty replies, control/unprintable characters, incomplete exponents (e.g. `1.0E`),
    /// non-finite values (`NaN`, `inf`, `1e999`), and IEEE-488/SCPI overload sentinels (`>= 9.9e36`).
    pub fn parse_voltage_reply(reply: &str) -> Result<f64, String> {
        let trimmed = reply.trim();
        if trimmed.is_empty() {
            return Err(format!("Empty detector reply: {reply:?}"));
        }
        if trimmed
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            return Err(format!(
                "Unprintable control character in detector reply: {reply:?}"
            ));
        }
        let first = trimmed
            .split(|c: char| c == ',' || c.is_whitespace())
            .find(|tok| !tok.is_empty())
            .ok_or_else(|| format!("Empty detector reply: {reply:?}"))?;
        // Strip only recognized trailing voltage unit suffixes (e.g. "NVDC", "VDC", "V") so
        // incomplete scientific exponents like "1.0E" are never silently truncated to "1.0".
        let upper = first.to_ascii_uppercase();
        let unit_len = [
            "NVDC", "UVDC", "MVDC", "KVDC", "NVAC", "UVAC", "MVAC", "KVAC", "VDC", "VAC", "NV",
            "UV", "MV", "KV", "V",
        ]
        .iter()
        .find(|&&u| upper.ends_with(u) && upper.len() > u.len())
        .map(|u| u.len())
        .unwrap_or(0);
        let cleaned = &first[..first.len() - unit_len];
        let val = cleaned
            .parse::<f64>()
            .map_err(|e| format!("Invalid detector voltage {reply:?}: {e}"))?;
        if !val.is_finite() {
            return Err(format!("Non-finite detector voltage: {reply:?}"));
        }
        if val.abs() >= crate::smu::SMU_OVERLOAD_THRESHOLD {
            return Err(format!("Detector overload reading: {reply:?}"));
        }
        Ok(val)
    }
}

/// Computes the 3-point Keithley Delta-Mode voltage `V_delta = (V1 - 2*V2 + V3) / 4`
/// (cancels both constant thermoelectric EMF offset and linear thermal drift) or
/// 2-point `(V1 - V2) / 2` when `cancel_linear_drift == false`.
pub fn compute_delta_voltage(
    v_pos1: f64,
    v_neg: f64,
    v_pos2: f64,
    cancel_linear_drift: bool,
) -> f64 {
    if cancel_linear_drift {
        (v_pos1 - 2.0 * v_neg + v_pos2) * 0.25
    } else {
        (v_pos1 - v_neg) * 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_mode_three_point_cancels_offset_and_linear_thermal_drift() {
        // True DUT voltage = +100 uV for +I, -100 uV for -I
        // Thermal EMF = +25 uV + 5 uV * step
        let v_dut = 100e-6;
        let v1 = v_dut + 25e-6; // step 0
        let v2 = -v_dut + 30e-6; // step 1
        let v3 = v_dut + 35e-6; // step 2
        let v_delta = compute_delta_voltage(v1, v2, v3, true);
        assert!(
            (v_delta - v_dut).abs() < 1e-12,
            "Expected exact cancellation to {v_dut}, got {v_delta}"
        );
    }

    #[test]
    fn keithley2600_multi_node_expands_single_and_dual_channel_models() {
        let cfg = Keithley2600SeriesConfig {
            nodes: vec![
                Keithley2600NodeConfig {
                    node_id: 1,
                    model: Keithley2600Model::K2602AB,
                    gpib_pad: 26,
                },
                Keithley2600NodeConfig {
                    node_id: 2,
                    model: Keithley2600Model::K2635AB,
                    gpib_pad: 27,
                },
            ],
        };
        let chs = cfg.active_channels();
        assert_eq!(chs.len(), 3);
        assert_eq!(cfg.tsp_channel_expr(1), "node[1].smua");
        assert_eq!(cfg.tsp_channel_expr(2), "node[1].smub");
        assert_eq!(cfg.tsp_channel_expr(3), "node[2].smua");
        assert!((chs[2].envelope.min_current_resolution_a - 1e-15).abs() < 1e-18);
    }

    #[test]
    fn keithley2400_multi_unit_stack_exposes_distinct_envelopes() {
        let cfg = Keithley2400SeriesConfig {
            units: vec![
                Keithley2400UnitConfig {
                    unit_index: 1,
                    model: Keithley2400Model::K2410,
                    gpib_pad: 24,
                },
                Keithley2400UnitConfig {
                    unit_index: 2,
                    model: Keithley2400Model::K2440,
                    gpib_pad: 25,
                },
            ],
        };
        let chs = cfg.active_channels();
        assert_eq!(chs.len(), 2);
        assert_eq!(chs[0].envelope.max_voltage_v, 1100.0);
        assert_eq!(chs[1].envelope.max_current_a, 5.25);
    }

    #[test]
    fn keithley6430_preamp_vs_mainframe_resolution() {
        assert_eq!(
            Keithley6430Option::MainframeOnly
                .envelope()
                .min_current_resolution_a,
            10e-12
        );
        assert_eq!(
            Keithley6430Option::MainframeWithPreAmp
                .envelope()
                .min_current_resolution_a,
            10e-18
        );
    }

    #[test]
    fn parse_voltage_reply_rejects_overload_non_finite_and_incomplete_exponent() {
        assert!(
            (DeltaDetectorKind::parse_voltage_reply("+1.2345E-03NVDC").unwrap() - 1.2345e-3).abs()
                < 1e-12
        );
        assert!((DeltaDetectorKind::parse_voltage_reply("-5.000VDC").unwrap() + 5.0).abs() < 1e-12);
        assert!(DeltaDetectorKind::parse_voltage_reply("9.9E37").is_err());
        assert!(DeltaDetectorKind::parse_voltage_reply("9.91E+37").is_err());
        assert!(DeltaDetectorKind::parse_voltage_reply("-9.91E+37").is_err());
        assert!(DeltaDetectorKind::parse_voltage_reply("1e999").is_err());
        assert!(DeltaDetectorKind::parse_voltage_reply("1.0E").is_err());
        assert!(DeltaDetectorKind::parse_voltage_reply("NaN").is_err());
        assert!(DeltaDetectorKind::parse_voltage_reply("inf").is_err());
        assert!(DeltaDetectorKind::parse_voltage_reply("-inf").is_err());
        assert!(DeltaDetectorKind::parse_voltage_reply("\x01\x02\x07").is_err());
    }

    #[test]
    fn keithley_2400_lv_has_21v_limit_and_detects_before_2400() {
        let detected = Keithley2400Model::detect_from_idn(
            "KEITHLEY INSTRUMENTS INC.,MODEL 2400-LV,1234567,C32",
        );
        assert_eq!(detected, Some(Keithley2400Model::K2400Lv));
        let env = Keithley2400Model::K2400Lv.envelope();
        assert_eq!(env.max_voltage_v, 21.0);
        assert!(env.validate_operating_point(20.0, 1.0).is_ok());
        assert!(env.validate_operating_point(25.0, 0.1).is_err());
        assert!(env.validate_operating_point(200.0, 0.01).is_err());
    }
}
