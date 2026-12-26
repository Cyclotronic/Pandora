//! Native driver and protocol generator for the **Keithley 2450 / 2460 / 2470 Graphical Touch
//! SourceMeter (SMU) Series**.
//!
//! Unlike the legacy Keithley 2400/2410/2420 SCPI command set, the 2450/2460/2470 instruments use
//! a completely redesigned native SCPI command tree (`:SOUR:VOLT:ILIM`, `:SENS:<fn>:RSEN`,
//! `:READ? "defbuffer1", SOUR, READ`) AND also support native **TSP (Lua)** (`smu.source.*`,
//! `smu.measure.*`). Operators can select either `SCPI` or `TSP (Lua)` mode per instrument so
//! Pandora-PPA interoperates seamlessly alongside third-party software.

use crate::smu::{SmuChannelSetup, SmuChannelSpec, SmuEnvelope, SmuSenseMode, SmuSourceMode};
use serde::{Deserialize, Serialize};

/// Specific model variant within the Keithley 2450 / 2460 / 2470 Series.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2450Model {
    #[default]
    K2450,
    K2460,
    K2470,
}

impl Keithley2450Model {
    pub const ALL: [Self; 3] = [Self::K2450, Self::K2460, Self::K2470];

    pub const fn short_code(self) -> &'static str {
        match self {
            Self::K2450 => "2450",
            Self::K2460 => "2460",
            Self::K2470 => "2470",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::K2450 => "2450 (±210 V / ±1.05 A, 22 W, 10 fA, Triax)",
            Self::K2460 => "2460 High-Current (±105 V / ±7.35 A, 100 W, 1 pA)",
            Self::K2470 => "2470 High-Voltage (±1100 V / ±1.05 A, 22 W, 10 fA, HV Triax)",
        }
    }

    /// Manual-verified discrete DC voltage source/measure ranges (Volts).
    pub const fn voltage_ranges(self) -> &'static [f64] {
        match self {
            Self::K2450 => &[0.02, 0.2, 2.0, 20.0, 200.0],
            Self::K2460 => &[0.2, 2.0, 7.0, 10.0, 20.0, 100.0],
            Self::K2470 => &[0.2, 2.0, 20.0, 200.0, 1000.0],
        }
    }

    /// Manual-verified discrete DC current source/measure ranges (Amperes).
    pub const fn current_ranges(self) -> &'static [f64] {
        match self {
            Self::K2450 | Self::K2470 => {
                &[10e-9, 100e-9, 1e-6, 10e-6, 100e-6, 1e-3, 10e-3, 100e-3, 1.0]
            }
            Self::K2460 => &[1e-6, 10e-6, 100e-6, 1e-3, 10e-3, 100e-3, 1.0, 4.0, 5.0, 7.0],
        }
    }

    /// Manual-verified safe operating envelope.
    pub const fn envelope(self) -> SmuEnvelope {
        match self {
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

    pub fn detect_from_idn(idn: &str) -> Option<Self> {
        let u = idn.to_ascii_uppercase();
        if u.contains("2470") {
            Some(Self::K2470)
        } else if u.contains("2460") {
            Some(Self::K2460)
        } else if u.contains("2450") {
            Some(Self::K2450)
        } else {
            None
        }
    }
}

/// Active remote command set on the Keithley 2450 / 2460 / 2470 instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2450CommandSet {
    /// Native 2450/2460/2470 SCPI (factory default).
    #[default]
    Scpi,
    /// Native 2450/2460/2470 TSP (Lua).
    TspLua,
}

impl Keithley2450CommandSet {
    pub const ALL: [Self; 2] = [Self::Scpi, Self::TspLua];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Scpi => "Native 2450 SCPI",
            Self::TspLua => "Native 2450 TSP (Lua)",
        }
    }
}

/// Terminal routing selector (`:ROUT:TERM FRON|REAR` / `smu.measure.terminals`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2450Terminals {
    #[default]
    Front,
    Rear,
}

impl Keithley2450Terminals {
    pub const ALL: [Self; 2] = [Self::Front, Self::Rear];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Front => "Front Panel",
            Self::Rear => "Rear Panel (Triax / HV)",
        }
    }
}

/// Output-off state mode (`:OUTP:SMOD` / `smu.source.offmode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2450OffMode {
    #[default]
    Normal,
    HighZ,
    Zero,
    Guard,
}

impl Keithley2450OffMode {
    pub const ALL: [Self; 4] = [Self::Normal, Self::HighZ, Self::Zero, Self::Guard];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal (0 V / low-I)",
            Self::HighZ => "High-Z (Open Relay)",
            Self::Zero => "Zero (0 V / V-source)",
            Self::Guard => "Guard (0 A / I-source)",
        }
    }
}

/// Digital averaging filter mode (`:SENS:<fn>:AVER:TCON` / `smu.measure.filter.type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2450FilterType {
    #[default]
    Repeat,
    Moving,
}

impl Keithley2450FilterType {
    pub const ALL: [Self; 2] = [Self::Repeat, Self::Moving];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Repeat => "Repeat Average",
            Self::Moving => "Moving Average",
        }
    }
}

/// Complete native hardware configuration for a Keithley 2450 / 2460 / 2470 SMU.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Keithley2450Config {
    pub model: Keithley2450Model,
    pub command_set: Keithley2450CommandSet,
    pub terminals: Keithley2450Terminals,
    pub off_mode: Keithley2450OffMode,
    /// Fixed source range (`None` = explicit auto-range off only if set, else fixed range).
    pub source_range: Option<f64>,
    /// Fixed measure range (`None` = auto-range).
    pub measure_range: Option<f64>,
    /// Enable source readback (`:SOUR:<fn>:READ:BACK ON` / `smu.source.readback = smu.ON`).
    pub source_readback: bool,
    /// Enable auto-zero (`:SENS:AZER ON` / `smu.measure.autozero.enable = smu.ON`).
    pub auto_zero: bool,
    /// Enable digital averaging filter.
    pub filter_enabled: bool,
    pub filter_type: Keithley2450FilterType,
    pub filter_count: u8,
}

impl Default for Keithley2450Config {
    fn default() -> Self {
        Self {
            model: Keithley2450Model::K2450,
            command_set: Keithley2450CommandSet::Scpi,
            terminals: Keithley2450Terminals::Front,
            off_mode: Keithley2450OffMode::Normal,
            source_range: Some(20.0),
            measure_range: Some(100e-3),
            source_readback: true,
            auto_zero: true,
            filter_enabled: false,
            filter_type: Keithley2450FilterType::Repeat,
            filter_count: 10,
        }
    }
}

impl Keithley2450Config {
    pub fn active_channels(&self) -> Vec<SmuChannelSpec> {
        vec![SmuChannelSpec {
            channel_id: 1,
            label: format!(
                "CH1 — Keithley {} ({})",
                self.model.short_code(),
                self.command_set.label()
            ),
            module_label: format!("Keithley {} SMU", self.model.short_code()),
            envelope: self.model.envelope(),
        }]
    }

    /// Generates the complete native 2450/2460/2470 configuration command sequence in either
    /// SCPI or TSP (Lua) mode, explicitly programming every hardware parameter.
    pub fn configure_channel_commands(&self, setup: &SmuChannelSetup) -> Vec<String> {
        let nplc = setup.nplc.clamp(0.01, 10.0);
        let comp = setup.compliance_limit.abs();
        let fcount = self.filter_count.clamp(1, 100);
        let is_4w = setup.sense_mode == SmuSenseMode::FourWireKelvin;

        match self.command_set {
            Keithley2450CommandSet::Scpi => {
                let mut cmds = Vec::new();
                cmds.push(match self.terminals {
                    Keithley2450Terminals::Front => ":ROUT:TERM FRON".to_string(),
                    Keithley2450Terminals::Rear => ":ROUT:TERM REAR".to_string(),
                });
                cmds.push(match self.off_mode {
                    Keithley2450OffMode::Normal => ":OUTP:SMOD NORM".to_string(),
                    Keithley2450OffMode::HighZ => ":OUTP:SMOD HIMP".to_string(),
                    Keithley2450OffMode::Zero => ":OUTP:SMOD ZERO".to_string(),
                    Keithley2450OffMode::Guard => ":OUTP:SMOD GUAR".to_string(),
                });

                let (src_fn, sens_fn, lim_cmd, lvl_cmd) = match setup.source_mode {
                    SmuSourceMode::Voltage => (
                        "VOLT",
                        "CURR",
                        format!(":SOUR:VOLT:ILIM {comp:.6E}"),
                        format!(":SOUR:VOLT {:.6}", setup.source_level),
                    ),
                    SmuSourceMode::Current => (
                        "CURR",
                        "VOLT",
                        format!(":SOUR:CURR:VLIM {comp:.4}"),
                        format!(":SOUR:CURR {:.6E}", setup.source_level),
                    ),
                };

                cmds.push(format!(":SOUR:FUNC {src_fn}"));
                if let Some(sr) = self.source_range {
                    cmds.push(format!(":SOUR:{src_fn}:RANG:AUTO OFF"));
                    cmds.push(format!(":SOUR:{src_fn}:RANG {sr:.6E}"));
                } else {
                    cmds.push(format!(":SOUR:{src_fn}:RANG:AUTO ON"));
                }
                cmds.push(format!(
                    ":SOUR:{src_fn}:READ:BACK {}",
                    if self.source_readback { "ON" } else { "OFF" }
                ));
                cmds.push(lim_cmd);

                cmds.push(format!(":SENS:FUNC \"{sens_fn}\""));
                if let Some(mr) = self.measure_range {
                    cmds.push(format!(":SENS:{sens_fn}:RANG:AUTO OFF"));
                    cmds.push(format!(":SENS:{sens_fn}:RANG {mr:.6E}"));
                } else {
                    cmds.push(format!(":SENS:{sens_fn}:RANG:AUTO ON"));
                }
                cmds.push(format!(":SENS:{sens_fn}:NPLC {nplc:.3}"));
                cmds.push(format!(
                    ":SENS:{sens_fn}:RSEN {}",
                    if is_4w { "ON" } else { "OFF" }
                ));
                cmds.push(format!(
                    ":SENS:AZER {}",
                    if self.auto_zero { "ON" } else { "OFF" }
                ));
                if self.filter_enabled {
                    cmds.push(format!(
                        ":SENS:{sens_fn}:AVER:TCON {}",
                        match self.filter_type {
                            Keithley2450FilterType::Repeat => "REP",
                            Keithley2450FilterType::Moving => "MOV",
                        }
                    ));
                    cmds.push(format!(":SENS:{sens_fn}:AVER:COUN {fcount}"));
                    cmds.push(format!(":SENS:{sens_fn}:AVER ON"));
                } else {
                    cmds.push(format!(":SENS:{sens_fn}:AVER OFF"));
                }
                cmds.push(lvl_cmd);
                cmds
            }
            Keithley2450CommandSet::TspLua => {
                let mut cmds = Vec::new();
                cmds.push(match self.terminals {
                    Keithley2450Terminals::Front => {
                        "smu.measure.terminals = smu.TERMINALS_FRONT".to_string()
                    }
                    Keithley2450Terminals::Rear => {
                        "smu.measure.terminals = smu.TERMINALS_REAR".to_string()
                    }
                });
                cmds.push(match self.off_mode {
                    Keithley2450OffMode::Normal => {
                        "smu.source.offmode = smu.OFFMODE_NORMAL".to_string()
                    }
                    Keithley2450OffMode::HighZ => {
                        "smu.source.offmode = smu.OFFMODE_HIGHZ".to_string()
                    }
                    Keithley2450OffMode::Zero => {
                        "smu.source.offmode = smu.OFFMODE_ZERO".to_string()
                    }
                    Keithley2450OffMode::Guard => {
                        "smu.source.offmode = smu.OFFMODE_GUARD".to_string()
                    }
                });

                match setup.source_mode {
                    SmuSourceMode::Voltage => {
                        cmds.push("smu.source.func = smu.FUNC_DC_VOLTAGE".to_string());
                        cmds.push("smu.measure.func = smu.FUNC_DC_CURRENT".to_string());
                        cmds.push(format!("smu.source.ilimit.level = {comp:.6E}"));
                    }
                    SmuSourceMode::Current => {
                        cmds.push("smu.source.func = smu.FUNC_DC_CURRENT".to_string());
                        cmds.push("smu.measure.func = smu.FUNC_DC_VOLTAGE".to_string());
                        cmds.push(format!("smu.source.vlimit.level = {comp:.4}"));
                    }
                }

                if let Some(sr) = self.source_range {
                    cmds.push("smu.source.autorange = smu.OFF".to_string());
                    cmds.push(format!("smu.source.range = {sr:.6E}"));
                } else {
                    cmds.push("smu.source.autorange = smu.ON".to_string());
                }
                cmds.push(format!(
                    "smu.source.readback = {}",
                    if self.source_readback {
                        "smu.ON"
                    } else {
                        "smu.OFF"
                    }
                ));

                if let Some(mr) = self.measure_range {
                    cmds.push("smu.measure.autorange = smu.OFF".to_string());
                    cmds.push(format!("smu.measure.range = {mr:.6E}"));
                } else {
                    cmds.push("smu.measure.autorange = smu.ON".to_string());
                }
                cmds.push(format!("smu.measure.nplc = {nplc:.3}"));
                cmds.push(if is_4w {
                    "smu.measure.sense = smu.SENSE_4WIRE".to_string()
                } else {
                    "smu.measure.sense = smu.SENSE_2WIRE".to_string()
                });
                cmds.push(format!(
                    "smu.measure.autozero.enable = {}",
                    if self.auto_zero { "smu.ON" } else { "smu.OFF" }
                ));
                if self.filter_enabled {
                    cmds.push(match self.filter_type {
                        Keithley2450FilterType::Repeat => {
                            "smu.measure.filter.type = smu.FILTER_REPEAT_AVG".to_string()
                        }
                        Keithley2450FilterType::Moving => {
                            "smu.measure.filter.type = smu.FILTER_MOVING_AVG".to_string()
                        }
                    });
                    cmds.push(format!("smu.measure.filter.count = {fcount}"));
                    cmds.push("smu.measure.filter.enable = smu.ON".to_string());
                } else {
                    cmds.push("smu.measure.filter.enable = smu.OFF".to_string());
                }
                cmds.push(format!("smu.source.level = {:.6E}", setup.source_level));
                cmds
            }
        }
    }

    pub fn set_source_level_command(&self, setup: &SmuChannelSetup) -> String {
        match self.command_set {
            Keithley2450CommandSet::Scpi => match setup.source_mode {
                SmuSourceMode::Voltage => format!(":SOUR:VOLT {:.6}", setup.source_level),
                SmuSourceMode::Current => format!(":SOUR:CURR {:.6E}", setup.source_level),
            },
            Keithley2450CommandSet::TspLua => {
                format!("smu.source.level = {:.6E}", setup.source_level)
            }
        }
    }

    pub fn output_on_command(&self) -> String {
        match self.command_set {
            Keithley2450CommandSet::Scpi => ":OUTP ON".to_string(),
            Keithley2450CommandSet::TspLua => "smu.source.output = smu.ON".to_string(),
        }
    }

    pub fn emergency_off_commands(&self) -> Vec<String> {
        match self.command_set {
            Keithley2450CommandSet::Scpi => vec![":OUTP OFF".to_string(), ":ABOR".to_string()],
            Keithley2450CommandSet::TspLua => vec!["smu.source.output = smu.OFF".to_string()],
        }
    }

    pub fn emergency_reset_commands(&self) -> Vec<String> {
        match self.command_set {
            Keithley2450CommandSet::Scpi => vec!["*RST".to_string(), "*CLS".to_string()],
            Keithley2450CommandSet::TspLua => vec!["reset()".to_string()],
        }
    }

    pub fn measure_iv_query(&self) -> String {
        match self.command_set {
            Keithley2450CommandSet::Scpi => ":READ? \"defbuffer1\", SOUR, READ".to_string(),
            Keithley2450CommandSet::TspLua => {
                "print(smu.source.level, smu.measure.read())".to_string()
            }
        }
    }

    /// Parses a native 2450/2460/2470 SCPI (`SOUR,READ`) or TSP (`source_level\tmeas_val`) reply
    /// into `(voltage_v, current_a)` given the active `source_mode`.
    pub fn parse_iv_reply(reply: &str, source_mode: SmuSourceMode) -> Result<(f64, f64), String> {
        let trimmed = reply.trim();
        if trimmed.is_empty() {
            return Err("Empty Keithley 2450 Series measurement reply".to_string());
        }
        let toks: Vec<&str> = trimmed
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|t| !t.is_empty())
            .collect();
        if toks.len() < 2 {
            return Err(format!("Unexpected Keithley 2450 Series reply: {reply:?}"));
        }
        let src = toks[0]
            .parse::<f64>()
            .map_err(|e| format!("Invalid K2450 source value: {e}"))?;
        let meas = toks[1]
            .parse::<f64>()
            .map_err(|e| format!("Invalid K2450 measured value: {e}"))?;
        if !src.is_finite() || !meas.is_finite() {
            return Err(format!("Non-finite Keithley 2450 Series reply: {reply:?}"));
        }
        if src.abs() >= 9.9e36 || meas.abs() >= 9.9e36 {
            return Err(format!("Overload sentinel in K2450 reply: {reply:?}"));
        }
        match source_mode {
            SmuSourceMode::Voltage => Ok((src, meas)),
            SmuSourceMode::Current => Ok((meas, src)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_transport::{check_gate, WriteGateMode};

    #[test]
    fn k2450_scpi_and_tsp_commands_pass_write_gate_and_enforce_hv() {
        let setup = SmuChannelSetup {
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
        let gate_lv = WriteGateMode::SmuCharacterization {
            allow_hv_above_100v: false,
        };

        for mode in Keithley2450CommandSet::ALL {
            let cfg = Keithley2450Config {
                model: Keithley2450Model::K2470,
                command_set: mode,
                terminals: Keithley2450Terminals::Rear,
                off_mode: Keithley2450OffMode::HighZ,
                source_range: Some(20.0),
                measure_range: Some(100e-3),
                filter_enabled: true,
                ..Default::default()
            };
            let cmds = cfg.configure_channel_commands(&setup);
            assert!(!cmds.is_empty());
            for c in &cmds {
                check_gate(c, gate_lv).unwrap_or_else(|e| panic!("failed gate on `{c}`: {e}"));
            }
            for c in cfg.emergency_off_commands() {
                check_gate(&c, WriteGateMode::ReadOnly)
                    .unwrap_or_else(|e| panic!("emergency off `{c}` failed ReadOnly: {e}"));
            }

            // HV (>100 V) must be blocked when allow_hv_above_100v == false
            let mut hv_setup = setup.clone();
            hv_setup.source_level = 250.0;
            let hv_cmd = cfg.set_source_level_command(&hv_setup);
            assert!(
                check_gate(&hv_cmd, gate_lv).is_err(),
                "HV command `{hv_cmd}` must be blocked"
            );
            assert!(check_gate(
                &hv_cmd,
                WriteGateMode::SmuCharacterization {
                    allow_hv_above_100v: true
                }
            )
            .is_ok());
        }
    }

    #[test]
    fn k2450_parse_iv_reply_handles_scpi_and_tsp() {
        let (v, i) =
            Keithley2450Config::parse_iv_reply("5.000123,1.2345e-3", SmuSourceMode::Voltage)
                .unwrap();
        assert!((v - 5.000123).abs() < 1e-9);
        assert!((i - 1.2345e-3).abs() < 1e-12);

        let (v2, i2) =
            Keithley2450Config::parse_iv_reply("1.0000e-2\t0.51234", SmuSourceMode::Current)
                .unwrap();
        assert!((v2 - 0.51234).abs() < 1e-9);
        assert!((i2 - 0.01).abs() < 1e-12);
    }
}
