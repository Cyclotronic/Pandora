//! Typed SCPI driver and specifications for the **Keithley / Tektronix DMM6500**
//! 6.5-Digit Graphical Touchscreen Multimeter (SCPI mode over LAN port 5025, USBTMC, or GPIB).
//!
//! Covers DC/AC Voltage, DC/AC Current, 2-Wire/4-Wire Resistance, Capacitance, Temperature,
//! Frequency, Period, Diode, Continuity, DC Voltage Ratio, optional 2000-SCAN / 2001-TCSCAN
//! 10-channel scanner cards, Auto-Zero, Offset Compensation, and Hi-Z / 10 MΩ input impedance.

use pandora_transport::{GpibSession, TransportError};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

pub const DMM6500_DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(5);
pub const DMM6500_DEFAULT_LXI_PORT: u16 = 5025;
pub const DMM6500_DEFAULT_GPIB_PAD: u8 = 16;

pub const DMM6500_DCV_RANGES_V: &[(f64, &str)] = &[
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (1000.0, "1000 V"),
];

pub const DMM6500_ACV_RANGES_V: &[(f64, &str)] = &[
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (750.0, "750 V"),
];

pub const DMM6500_DCI_RANGES_A: &[(f64, &str)] = &[
    (10e-6, "10 uA"),
    (100e-6, "100 uA"),
    (1e-3, "1 mA"),
    (10e-3, "10 mA"),
    (100e-3, "100 mA"),
    (1.0, "1 A"),
    (3.0, "3 A"),
    (10.0, "10 A (Rear)"),
];

pub const DMM6500_ACI_RANGES_A: &[(f64, &str)] = &[
    (100e-6, "100 uA"),
    (1e-3, "1 mA"),
    (10e-3, "10 mA"),
    (100e-3, "100 mA"),
    (1.0, "1 A"),
    (3.0, "3 A"),
    (10.0, "10 A (Rear)"),
];

pub const DMM6500_OHM_RANGES: &[(f64, &str)] = &[
    (10.0, "10 Ohm (4W)"),
    (100.0, "100 Ohm"),
    (1e3, "1 kOhm"),
    (10e3, "10 kOhm"),
    (100e3, "100 kOhm"),
    (1e6, "1 MOhm"),
    (10e6, "10 MOhm"),
    (100e6, "100 MOhm"),
];

pub const DMM6500_CAP_RANGES_F: &[(f64, &str)] = &[
    (1e-9, "1 nF"),
    (10e-9, "10 nF"),
    (100e-9, "100 nF"),
    (1e-6, "1 uF"),
    (10e-6, "10 uF"),
    (100e-6, "100 uF"),
];

#[derive(Debug, Error)]
pub enum Dmm6500Error {
    #[error("transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("invalid DMM6500 reading: `{0}`")]
    ParseError(String),
    #[error("DMM6500 overload reading: `{0}`")]
    Overload(String),
}

/// Supported measurement functions on the Keithley / Tektronix DMM6500.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Dmm6500Function {
    #[default]
    DcVolts,
    AcVolts,
    DcCurrent,
    AcCurrent,
    Ohms2W,
    Ohms4W,
    Capacitance,
    Temperature,
    Frequency,
    Period,
    Diode,
    Continuity,
    DcVoltageRatio,
}

impl Dmm6500Function {
    pub const ALL: [Self; 13] = [
        Self::DcVolts,
        Self::AcVolts,
        Self::DcCurrent,
        Self::AcCurrent,
        Self::Ohms2W,
        Self::Ohms4W,
        Self::Capacitance,
        Self::Temperature,
        Self::Frequency,
        Self::Period,
        Self::Diode,
        Self::Continuity,
        Self::DcVoltageRatio,
    ];

    pub const fn scpi_func_name(self) -> &'static str {
        match self {
            Self::DcVolts => "VOLT:DC",
            Self::AcVolts => "VOLT:AC",
            Self::DcCurrent => "CURR:DC",
            Self::AcCurrent => "CURR:AC",
            Self::Ohms2W => "RES",
            Self::Ohms4W => "FRES",
            Self::Capacitance => "CAP",
            Self::Temperature => "TEMP",
            Self::Frequency => "FREQ:VOLT",
            Self::Period => "PER:VOLT",
            Self::Diode => "DIOD",
            Self::Continuity => "CONT",
            Self::DcVoltageRatio => "VOLT:DC:RAT",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::DcVolts => "DC Volts (DCV)",
            Self::AcVolts => "AC Volts (ACV)",
            Self::DcCurrent => "DC Current (DCI)",
            Self::AcCurrent => "AC Current (ACI)",
            Self::Ohms2W => "2-Wire Resistance (RES)",
            Self::Ohms4W => "4-Wire Resistance (FRES)",
            Self::Capacitance => "Capacitance (CAP)",
            Self::Temperature => "Temperature (TEMP)",
            Self::Frequency => "Frequency (FREQ)",
            Self::Period => "Period (PER)",
            Self::Diode => "Diode Test (DIOD)",
            Self::Continuity => "Continuity (CONT)",
            Self::DcVoltageRatio => "DC Voltage Ratio (RAT)",
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Self::DcVolts | Self::AcVolts | Self::Diode => "V",
            Self::DcCurrent | Self::AcCurrent => "A",
            Self::Ohms2W | Self::Ohms4W | Self::Continuity => "Ohm",
            Self::Capacitance => "F",
            Self::Temperature => "C",
            Self::Frequency => "Hz",
            Self::Period => "s",
            Self::DcVoltageRatio => "V/V",
        }
    }

    pub const fn supports_nplc(self) -> bool {
        matches!(
            self,
            Self::DcVolts
                | Self::DcCurrent
                | Self::Ohms2W
                | Self::Ohms4W
                | Self::Temperature
                | Self::DcVoltageRatio
        )
    }

    pub const fn supports_auto_zero(self) -> bool {
        self.supports_nplc()
    }

    pub const fn available_ranges(self) -> &'static [(f64, &'static str)] {
        match self {
            Self::DcVolts | Self::DcVoltageRatio => DMM6500_DCV_RANGES_V,
            Self::AcVolts => DMM6500_ACV_RANGES_V,
            Self::DcCurrent => DMM6500_DCI_RANGES_A,
            Self::AcCurrent => DMM6500_ACI_RANGES_A,
            Self::Ohms2W | Self::Ohms4W => DMM6500_OHM_RANGES,
            Self::Capacitance => DMM6500_CAP_RANGES_F,
            _ => &[],
        }
    }
}

/// DMM6500 DCV input impedance (`AUTO` = >10 GΩ on ≤10 V ranges, `OHM10M` = 10 MΩ on all ranges).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Dmm6500InputImpedance {
    #[default]
    AutoHiZ,
    Fixed10M,
}

impl Dmm6500InputImpedance {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::AutoHiZ => "AUTO",
            Self::Fixed10M => "OHM10M",
        }
    }
}

/// Measurement configuration for the Keithley / Tektronix DMM6500.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Dmm6500MeasureConfig {
    pub function: Dmm6500Function,
    /// `None` = Auto-range, `Some(fs)` = fixed full-scale range in SI units.
    pub range: Option<f64>,
    /// Integration time in Power Line Cycles (`0.0005` .. `15.0` at 60 Hz; `12.0` at 50 Hz).
    pub nplc: f64,
    pub auto_zero: bool,
    pub input_impedance: Dmm6500InputImpedance,
    pub line_sync: bool,
    /// Offset-compensated ohms (valid on 4-Wire Resistance ranges up to 10 kΩ).
    pub offset_comp: bool,
    /// Optional 10-channel scanner card channel (`1..=10`) when a 2000-SCAN / 2001-TCSCAN is installed.
    pub scanner_channel: Option<u8>,
}

impl Default for Dmm6500MeasureConfig {
    fn default() -> Self {
        Self {
            function: Dmm6500Function::DcVolts,
            range: None,
            nplc: 1.0,
            auto_zero: true,
            input_impedance: Dmm6500InputImpedance::AutoHiZ,
            line_sync: false,
            offset_comp: false,
            scanner_channel: None,
        }
    }
}

/// Parsed `*IDN?` identity for a Keithley / Tektronix DMM6500.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Dmm6500Identity {
    pub raw: String,
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
}

impl Dmm6500Identity {
    pub fn parse(raw: &str) -> Self {
        let parts: Vec<&str> = raw.trim().split(',').map(|s| s.trim()).collect();
        Self {
            raw: raw.trim().to_string(),
            manufacturer: parts.first().copied().unwrap_or("KEITHLEY").to_string(),
            model: parts.get(1).copied().unwrap_or("MODEL DMM6500").to_string(),
            serial: parts.get(2).copied().unwrap_or("UNKNOWN").to_string(),
            firmware: parts.get(3).copied().unwrap_or("UNKNOWN").to_string(),
        }
    }

    pub fn is_dmm6500(idn: &str) -> bool {
        idn.to_ascii_uppercase().contains("DMM6500")
    }
}

/// Typed SCPI driver for the **Keithley / Tektronix DMM6500**.
pub struct Dmm6500Driver<'a> {
    session: &'a mut dyn GpibSession,
    timeout: Duration,
}

impl<'a> Dmm6500Driver<'a> {
    pub fn new(session: &'a mut dyn GpibSession) -> Self {
        Self {
            session,
            timeout: DMM6500_DEFAULT_IO_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn identify(&mut self) -> Result<Dmm6500Identity, Dmm6500Error> {
        let raw = self.session.query("*IDN?", self.timeout)?;
        Ok(Dmm6500Identity::parse(&raw))
    }

    /// Generates the ordered SCPI configuration command list for a [`Dmm6500MeasureConfig`].
    pub fn build_configure_commands(cfg: &Dmm6500MeasureConfig) -> Vec<String> {
        let f = cfg.function.scpi_func_name();
        let mut cmds = Vec::with_capacity(8);
        cmds.push(format!(":SENS:FUNC \"{f}\""));
        if !cfg.function.available_ranges().is_empty() {
            match cfg.range {
                None => cmds.push(format!(":SENS:{f}:RANG:AUTO ON")),
                Some(r) if r.is_finite() && r > 0.0 => {
                    cmds.push(format!(":SENS:{f}:RANG:AUTO OFF"));
                    cmds.push(format!(":SENS:{f}:RANG {r:.6e}"));
                }
                _ => cmds.push(format!(":SENS:{f}:RANG:AUTO ON")),
            }
        }
        if cfg.function.supports_nplc() {
            let n = cfg.nplc.clamp(0.0005, 15.0);
            cmds.push(format!(":SENS:{f}:NPLC {n:.4}"));
        }
        if cfg.function.supports_auto_zero() {
            cmds.push(format!(
                ":SENS:{f}:AZER {}",
                if cfg.auto_zero { "ON" } else { "OFF" }
            ));
        }
        if matches!(cfg.function, Dmm6500Function::DcVolts) {
            cmds.push(format!(
                ":SENS:VOLT:DC:INP {}",
                cfg.input_impedance.scpi_token()
            ));
        }
        if matches!(cfg.function, Dmm6500Function::Ohms4W) {
            cmds.push(format!(
                ":SENS:FRES:OCOM {}",
                if cfg.offset_comp { "ON" } else { "OFF" }
            ));
        }
        if cfg.line_sync && cfg.function.supports_nplc() {
            cmds.push(format!(":SENS:{f}:LINE:SYNC ON"));
        }
        if let Some(ch) = cfg.scanner_channel {
            let c = ch.clamp(1, 10);
            cmds.push(format!(":ROUT:CLOS (@{c})"));
        }
        cmds
    }

    /// Programs the DMM6500 measurement function, range, NPLC, Auto-Zero, and impedance.
    pub fn configure(&mut self, cfg: &Dmm6500MeasureConfig) -> Result<(), Dmm6500Error> {
        for cmd in Self::build_configure_commands(cfg) {
            self.session.write(&cmd, self.timeout)?;
        }
        Ok(())
    }

    /// Triggers and fetches a single floating-point reading via `:READ?`.
    pub fn measure_single(&mut self) -> Result<f64, Dmm6500Error> {
        let raw = self.session.query(":READ?", self.timeout)?;
        Self::parse_reading(&raw)
    }

    /// Parses a numeric reading from a DMM6500 `:READ?` / `:FETC?` reply.
    pub fn parse_reading(raw: &str) -> Result<f64, Dmm6500Error> {
        let trimmed = raw.trim();
        let token = trimmed
            .split(|c: char| c == ',' || c.is_whitespace())
            .find(|s| !s.is_empty())
            .ok_or_else(|| Dmm6500Error::ParseError(trimmed.to_string()))?;
        let val: f64 = token
            .parse()
            .map_err(|_| Dmm6500Error::ParseError(trimmed.to_string()))?;
        if !val.is_finite() {
            return Err(Dmm6500Error::ParseError(trimmed.to_string()));
        }
        if val.abs() >= 9.9e36 {
            return Err(Dmm6500Error::Overload(trimmed.to_string()));
        }
        Ok(val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_transport::{check_gate, EndpointConfig, WriteGateMode};
    use std::collections::VecDeque;

    struct MockDmm6500Session {
        endpoint: EndpointConfig,
        gate: WriteGateMode,
        tx_log: Vec<String>,
        rx_queue: VecDeque<String>,
    }

    impl MockDmm6500Session {
        fn new(gate: WriteGateMode, replies: &[&str]) -> Self {
            Self {
                endpoint: EndpointConfig::Simulated {
                    profile: "dmm6500".into(),
                    pad: DMM6500_DEFAULT_GPIB_PAD,
                },
                gate,
                tx_log: Vec::new(),
                rx_queue: replies.iter().map(|s| (*s).to_string()).collect(),
            }
        }
    }

    impl GpibSession for MockDmm6500Session {
        fn target_name(&self) -> &str {
            "MOCK_DMM6500"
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
    fn dmm6500_configures_and_reads_cleanly_under_smu_gate() {
        let mut sess = MockDmm6500Session::new(
            WriteGateMode::SmuCharacterization {
                allow_hv_above_100v: false,
            },
            &[
                "KEITHLEY INSTRUMENTS,MODEL DMM6500,04412345,1.7.12b",
                "+9.999874E+00",
            ],
        );
        let mut drv = Dmm6500Driver::new(&mut sess);
        let id = drv.identify().expect("identify");
        assert!(Dmm6500Identity::is_dmm6500(&id.raw));
        assert_eq!(id.model, "MODEL DMM6500");

        let cfg = Dmm6500MeasureConfig {
            function: Dmm6500Function::DcVolts,
            range: Some(10.0),
            nplc: 10.0,
            auto_zero: true,
            input_impedance: Dmm6500InputImpedance::AutoHiZ,
            line_sync: false,
            offset_comp: false,
            scanner_channel: None,
        };
        drv.configure(&cfg).expect("configure");
        let val = drv.measure_single().expect("measure");
        assert!((val - 9.999874).abs() < 1e-9);
        assert!(sess.tx_log.iter().any(|c| c == ":SENS:FUNC \"VOLT:DC\""));
        assert!(sess.tx_log.iter().any(|c| c == ":SENS:VOLT:DC:INP AUTO"));
    }

    #[test]
    fn dmm6500_rejects_overload_and_non_finite() {
        assert!(Dmm6500Driver::parse_reading("9.9E+37").is_err());
        assert!(Dmm6500Driver::parse_reading("NaN").is_err());
        assert!((Dmm6500Driver::parse_reading("-1.23456E-03").unwrap() + 1.23456e-3).abs() < 1e-12);
    }
}
